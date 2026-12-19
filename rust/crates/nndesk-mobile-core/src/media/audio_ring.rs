//! 面向移动端硬实时音频回调（CoreAudio `AVAudioSourceNode` / Android `AudioTrack`）的零堆分配无锁双声道环形缓冲。
//!
//! 设计原因与约束：
//! - 共享库 `LockFreeAudioRingBuffer::pop_into` 以 `&mut Vec<f32>` 为目标，不直接支持固定栈数组切片弹出；
//! - 本模块提供基于 2 次幂预分配 `Box<[f32]>` 与 `Acquire/Release` 原子游标的 `pop_slice(&mut [f32])`，
//!   使实时渲染线程完全在固定栈数组上完成拉取，彻底消除 `Mutex::lock()` 与动态内存分配；
//! - 每次读写强制按双声道帧（偶数样本 `& !1`）对齐，从数学上根绝环形满载截断时左右声道错位反转。
//!
//! @author kongweiguang

use std::{
    cell::UnsafeCell,
    sync::atomic::{AtomicUsize, Ordering},
};

/// 严格按双声道帧对齐的单生产者单消费者无锁 `f32` 环形缓冲。
pub struct LockFreeStereoRingBuffer {
    storage: UnsafeCell<Box<[f32]>>,
    mask: usize,
    capacity: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    /// 生产者请求丢弃的逻辑写游标水位（仅由生产者更新，避免跨线程并发写 `read_pos` 导致数据竞争）。
    discard_until: AtomicUsize,
    /// 生产者单调递增的清空代次（与 `acked_clear_gen` 配对，免疫 32 位 `usize` 回绕）。
    clear_gen: AtomicUsize,
    /// 消费者最近确认的清空代次（仅由消费者更新）。
    acked_clear_gen: AtomicUsize,
}

// SAFETY: 生产者独占更新 `write_pos`（由 MobileAudioEngine 的 playout worker 与静音控制共用 producer 锁串行化），
// 实时音频消费者读取互不相交的已发布区间并更新 `read_pos`，通过 `Acquire/Release` 建立跨线程同步。
unsafe impl Sync for LockFreeStereoRingBuffer {}
unsafe impl Send for LockFreeStereoRingBuffer {}

impl LockFreeStereoRingBuffer {
    /// 创建容量不小于 `min_samples`（下限 1024，自动向上取 2 次幂）的预分配无锁双声道环形缓冲。
    pub fn with_min_capacity(min_samples: usize) -> Self {
        let capacity = min_samples.max(1024).next_power_of_two();
        Self {
            storage: UnsafeCell::new(vec![0.0_f32; capacity].into_boxed_slice()),
            mask: capacity - 1,
            capacity,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
            discard_until: AtomicUsize::new(0),
            clear_gen: AtomicUsize::new(0),
            acked_clear_gen: AtomicUsize::new(0),
        }
    }

    /// 生产者侧无锁标记清空当前已入队的全部历史样本，由消费者在下一次拉取前原子前推 `read_pos` 跳过。
    ///
    /// 设计原因与约束：
    /// - SPSC 环形缓冲严禁生产者直接改写 `read_pos`，否则会与正在读取旧槽位的硬实时音频消费线程产生数据竞争；
    /// - 记录 `discard_until = write_pos` 并递增 `clear_gen` 可在 100% 无锁与内存安全的前提下令静音前积压样本立即失效，
    ///   防止解除静音瞬间回放最多 160ms 的静音前陈旧 PCM 爆发音。
    pub fn clear(&self) {
        let w = self.write_pos.load(Ordering::Relaxed);
        self.discard_until.store(w, Ordering::Release);
        self.clear_gen.fetch_add(1, Ordering::Release);
    }

    /// 返回当前环形缓冲内有效可读的 `f32` 样本总数快照（已扣除待消费者跳过的静音清空区间）。
    pub fn available_read(&self) -> usize {
        let r = self.read_pos.load(Ordering::Relaxed);
        let current_clear_gen = self.clear_gen.load(Ordering::Acquire);
        let acked = self.acked_clear_gen.load(Ordering::Relaxed);
        let discard = if current_clear_gen != acked {
            Some(self.discard_until.load(Ordering::Acquire))
        } else {
            None
        };
        let w = self.write_pos.load(Ordering::Acquire);
        let avail = w.wrapping_sub(r).min(self.capacity);
        let effective_r = match discard {
            Some(target) => {
                let skip = target.wrapping_sub(r);
                if skip > 0 && skip <= avail { target } else { r }
            }
            None => r,
        };
        w.wrapping_sub(effective_r).min(self.capacity)
    }

    /// 生产者侧无锁推入双声道交错 `f32` 样本切片；空间不足时仅写入可容纳的完整双声道帧前缀，绝不阻塞网络接收线程。
    pub fn push_slice(&self, samples: &[f32]) -> usize {
        let aligned_in = samples.len() & !1;
        if aligned_in == 0 {
            return 0;
        }
        let w = self.write_pos.load(Ordering::Relaxed);
        let r = self.read_pos.load(Ordering::Acquire);
        let used = w.wrapping_sub(r);
        let free = self.capacity.saturating_sub(used);
        let to_write = aligned_in.min(free) & !1;
        if to_write == 0 {
            return 0;
        }

        let start = w & self.mask;
        let first = to_write.min(self.capacity - start);
        let second = to_write - first;

        // SAFETY: `[start..start+first]` 与 `[0..second]` 位于消费者未读取的空闲槽位，写完后由 `Release` 原子发布。
        unsafe {
            let buf = &mut *self.storage.get();
            buf[start..start + first].copy_from_slice(&samples[..first]);
            if second > 0 {
                buf[..second].copy_from_slice(&samples[first..to_write]);
            }
        }
        self.write_pos
            .store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// 消费者侧零锁、零堆分配将双声道交错样本弹出至调用方栈切片 `out`，返回实际弹出的样本数（恒为偶数）。
    pub fn pop_slice(&self, out: &mut [f32]) -> usize {
        let max_aligned = out.len() & !1;
        if max_aligned == 0 {
            return 0;
        }
        let mut r = self.read_pos.load(Ordering::Relaxed);
        let current_clear_gen = self.clear_gen.load(Ordering::Acquire);
        if current_clear_gen != self.acked_clear_gen.load(Ordering::Relaxed) {
            let discard = self.discard_until.load(Ordering::Acquire);
            let w_clear = self.write_pos.load(Ordering::Acquire);
            let avail_clear = w_clear.wrapping_sub(r).min(self.capacity);
            let skip = discard.wrapping_sub(r);
            if skip > 0 && skip <= avail_clear {
                r = discard;
                self.read_pos.store(r, Ordering::Release);
            }
            self.acked_clear_gen
                .store(current_clear_gen, Ordering::Relaxed);
        }
        let w = self.write_pos.load(Ordering::Acquire);
        let avail = w.wrapping_sub(r).min(self.capacity);
        let to_read = avail.min(max_aligned) & !1;
        if to_read == 0 {
            return 0;
        }

        let start = r & self.mask;
        let first = to_read.min(self.capacity - start);
        let second = to_read - first;

        // SAFETY: `[start..start+first]` 与 `[0..second]` 已由生产者 `Release` 发布且在 `read_pos` 前推前不会被覆写。
        unsafe {
            let buf = &*self.storage.get();
            out[..first].copy_from_slice(&buf[start..start + first]);
            if second > 0 {
                out[first..to_read].copy_from_slice(&buf[..second]);
            }
        }
        self.read_pos
            .store(r.wrapping_add(to_read), Ordering::Release);
        to_read
    }
}
