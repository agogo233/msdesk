//! Android 极薄 JNI 零拷贝媒体与底层系统上下文初始化入口（绑定 `com.nndesk.mobile.core.NnDeskNativeBridge`）：
//! 1. `nativeInitAndroidRuntime`：一次性持有全局 `ApplicationContext` 引用并调用 `ndk_context::initialize_android_context`，
//!    根除 `iroh 1.5` (`netdev`) 在 Android 上枚举网络接口失败的底层根因，同时注册 `rustls` `ring` 提供器；
//! 2. `nativeAttachVideoSurface` / `nativeDetachVideoSurface`：通过整数句柄安全查询弱引用表，绑定/按代次同步释放 `ANativeWindow`；
//! 3. `nativeSetAndroidVideoCodecCapabilities`：注入 Kotlin `MediaCodecList` 实测的编解码器能力，驱动 4 档降级与真实组件选择；
//! 4. `nativePullPlaybackPcm16` / `nativePushMicPcm16`：零堆分配 JNI 数组区域拷贝驱动 48kHz 超低延迟双向音频。
//!
//! @author kongweiguang

/// 为 Android `nativePullPlaybackPcm16` 提供跨平台可测的无锁音频拉取与静默休眠判决。
///
/// 设计原因与约束：
/// - 当 `session_handle` 未命中活跃会话（已断开/无效句柄）或本地处于静音状态（`is_local_muted() == true`）时，
///   显式返回 `0` 而不填充或拷贝全零数组，让 Android `SessionAudioPump` 进入低功耗休眠而非 100Hz 空转写入 `AudioTrack`；
/// - 正常非静音播放期间返回实际填充的每声道帧数（`out_interleaved.len() / 2`）。
pub fn pull_session_playback_pcm16_or_idle(
    session_handle: i64,
    out_interleaved: &mut [i16],
) -> usize {
    if out_interleaved.len() < 2 {
        return 0;
    }
    let Some(engine) = crate::session::lookup_session_media_engine(session_handle) else {
        return 0;
    };
    if engine.audio().is_local_muted() {
        return 0;
    }
    engine.audio().pull_playback_pcm16(out_interleaved)
}

#[cfg(target_os = "android")]
mod android_exports {
    use std::{ffi::c_void, sync::OnceLock};

    use jni::{
        JNIEnv,
        objects::{GlobalRef, JClass, JObject, JShortArray, JString},
        sys::{JNI_FALSE, JNI_TRUE, jboolean, jint, jlong},
    };
    use ndk::native_window::NativeWindow;

    use crate::{
        media::android_codec::set_android_video_codec_capabilities_json,
        server_client::ensure_rustls_ring_provider, session::lookup_session_media_engine,
    };

    /// 进程级永久保活的 `ApplicationContext` JNI `GlobalRef`，确保传给 `ndk_context` 的 `jobject` 永不失效悬垂。
    static ANDROID_CONTEXT_GLOBAL: OnceLock<GlobalRef> = OnceLock::new();

    /// 初始化 Android `ndk_context`（供 `iroh`/`netdev` 读取系统网卡信息）与 `rustls` `ring` 密码学提供器。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeInitAndroidRuntime(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        app_context: JObject<'_>,
    ) {
        ensure_rustls_ring_provider();
        if app_context.is_null() {
            return;
        }
        if ANDROID_CONTEXT_GLOBAL.get().is_some() {
            return;
        }
        let Ok(vm) = env.get_java_vm() else {
            return;
        };
        // 优先提取 Application Context 防止持有短命 Activity 引用造成内存泄漏。
        let target_ctx = match env.call_method(
            &app_context,
            "getApplicationContext",
            "()Landroid/content/Context;",
            &[],
        ) {
            Ok(val) => val.l().unwrap_or(app_context),
            Err(_) => {
                let _ = env.exception_clear();
                app_context
            }
        };
        let Ok(global_ctx) = env.new_global_ref(&target_ctx) else {
            return;
        };
        let ctx_raw = global_ctx.as_obj().as_raw() as *mut c_void;
        let vm_raw = vm.get_java_vm_pointer() as *mut c_void;
        if ANDROID_CONTEXT_GLOBAL.set(global_ctx).is_ok() {
            // SAFETY: `vm_raw` 为进程级有效 `JavaVM*`，`ctx_raw` 已存入 `OnceLock<GlobalRef>` 进程生命周期内永不释放。
            unsafe {
                ndk_context::initialize_android_context(vm_raw, ctx_raw);
            }
        }
    }

    /// 将 Android `SurfaceView` 的 `Surface` 转换为 NDK `ANativeWindow` 并挂载至指定会话硬解引擎。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeAttachVideoSurface(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        surface: JObject<'_>,
        width_px: jint,
        height_px: jint,
    ) -> jlong {
        if surface.is_null() {
            return -1;
        }
        let Some(engine) = lookup_session_media_engine(session_handle) else {
            return -1;
        };
        // SAFETY: `env.get_native_interface()` 与非空 `surface.as_raw()` 在当前 JNI 调用栈帧有效，
        // `ANativeWindow_fromSurface` 内部会自动递增 `ANativeWindow` 引用计数并交由 `NativeWindow` RAII 管理。
        let maybe_window = unsafe {
            NativeWindow::from_surface(env.get_native_interface().cast(), surface.as_raw().cast())
        };
        if let Some(window) = maybe_window {
            return engine.attach_android_window(
                window,
                width_px.max(64) as u32,
                height_px.max(64) as u32,
            ) as jlong;
        }
        -1
    }

    /// 在 `surfaceDestroyed` 回调线程按 Surface 代次同步立即停机释放 `AMediaCodec` 与 `ANativeWindow`。
    /// 传入旧 Surface 的代次时直接忽略，防止异步销毁误拆刚重绑的新 Surface。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeDetachVideoSurface(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        surface_generation: jlong,
    ) {
        if let Some(engine) = lookup_session_media_engine(session_handle) {
            let expected_generation = (surface_generation > 0).then_some(surface_generation as u64);
            let _ = engine.detach_surface_for_generation(expected_generation);
        }
    }

    /// 注入 Kotlin `MediaCodecList` 真实探测得到的编解码器能力 JSON（HW/SW 候选名、尺寸与帧率上限）。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeSetAndroidVideoCodecCapabilities(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        capability_json: JString<'_>,
    ) {
        if capability_json.is_null() {
            return;
        }
        let Ok(raw) = env.get_string(&capability_json) else {
            return;
        };
        let raw: String = raw.into();
        let capabilities = set_android_video_codec_capabilities_json(&raw);
        tracing::debug!(
            "已注入 Android 视频解码能力：h264={} hevc={} max={}x{}@{}",
            capabilities.h264_supported,
            capabilities.hevc_supported,
            capabilities.max_width,
            capabilities.max_height,
            capabilities.max_fps
        );
    }

    /// 在 Choreographer doFrame 内同步采样当前 Surface 的 pending release 水位。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeCaptureSurfaceReleaseWatermark(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        surface_generation: jlong,
    ) -> jlong {
        if surface_generation <= 0 {
            return 0;
        }
        let Some(engine) = lookup_session_media_engine(session_handle) else {
            return 0;
        };
        engine.capture_surface_release_watermark(surface_generation as u64) as jlong
    }

    /// 只提交 doFrame 采样 cutoff 之前的呈现帧，晚释放帧留待下一次 Choreographer 采样。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativeCommitSurfacePresentation(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        surface_generation: jlong,
        cutoff_watermark: jlong,
    ) -> jboolean {
        if surface_generation <= 0 || cutoff_watermark <= 0 {
            return JNI_FALSE;
        }
        let Some(engine) = lookup_session_media_engine(session_handle) else {
            return JNI_FALSE;
        };
        if engine.commit_surface_presentation(surface_generation as u64, cutoff_watermark as u64) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }

    /// 零堆分配批量拉取 48kHz 双声道交错 PCM16 播放样本（栈上固定分块写回 `ShortArray`）。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativePullPlaybackPcm16(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        out_interleaved_pcm16: JShortArray<'_>,
        frames_per_channel: jint,
    ) -> jint {
        if out_interleaved_pcm16.is_null() || frames_per_channel <= 0 {
            return 0;
        }
        let Ok(arr_len) = env.get_array_length(&out_interleaved_pcm16) else {
            return 0;
        };
        let max_frames = (arr_len / 2).min(frames_per_channel).min(1_920) as usize;
        if max_frames == 0 {
            return 0;
        }
        let mut stack_pcm = [0i16; 3_840];
        let slice = &mut stack_pcm[..max_frames * 2];
        let pulled_frames = super::pull_session_playback_pcm16_or_idle(session_handle, slice);
        if pulled_frames == 0 {
            return 0;
        }
        if env
            .set_short_array_region(&out_interleaved_pcm16, 0, &slice[..pulled_frames * 2])
            .is_err()
        {
            return 0;
        }
        pulled_frames as jint
    }

    /// 零堆分配推入 48kHz 单声道麦克风 PCM16 样本并在满 10ms（480 样本）时触发 Opus 编码发包。
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_nndesk_mobile_core_NnDeskNativeBridge_nativePushMicPcm16(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        session_handle: jlong,
        in_mono_pcm16: JShortArray<'_>,
        samples: jint,
    ) -> jboolean {
        if in_mono_pcm16.is_null() || samples <= 0 {
            return JNI_FALSE;
        }
        let Some(engine) = lookup_session_media_engine(session_handle) else {
            return JNI_FALSE;
        };
        let Ok(arr_len) = env.get_array_length(&in_mono_pcm16) else {
            return JNI_FALSE;
        };
        let count = samples.min(arr_len).min(1_920) as usize;
        let mut stack_in = [0i16; 1_920];
        if env
            .get_short_array_region(&in_mono_pcm16, 0, &mut stack_in[..count])
            .is_err()
        {
            return JNI_FALSE;
        }
        if engine.audio().push_mic_pcm16(&stack_in[..count]) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }
}
