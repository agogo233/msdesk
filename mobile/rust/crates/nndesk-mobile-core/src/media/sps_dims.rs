//! H.264 / HEVC 序列参数集（SPS）纯 Rust 轻量解析：只提取扣除裁剪窗口后的真实显示宽高。
//! - H.264 扣除 `frame_crop_{left,right,top,bottom}_offset`（按 `ChromaArrayType` 与场编码换算裁剪单位）；
//! - HEVC 扣除 `conf_win_{left,right,top,bottom}_offset`（按 `SubWidthC/SubHeightC` 换算）；
//! - 供 iOS / 宿主渲染路径在切屏、虚拟屏分辨率变化时及时得到 `format_changed_size`，
//!   修复 1080p 宏块对齐成 1088p 后被误当真实尺寸的问题。
//!
//! @author kongweiguang

use nndesk_domain::VideoCodecKind;
use nndesk_media::codec::annex_b::ParameterSetCache;

/// 解析结果允许的最大边长，超出视为损坏 SPS。
const MAX_DIMENSION: u32 = 16_384;

/// 从参数集缓存里的最新 SPS 解析真实显示尺寸。
///
/// 设计原因：调用方只在本帧携带 SPS 时调用，避免每帧重复解析；AV1 无 SPS 概念直接返回 `None`。
pub fn sps_display_size(codec: VideoCodecKind, cache: &ParameterSetCache) -> Option<(u32, u32)> {
    let raw = cache.raw_sps()?;
    match codec {
        VideoCodecKind::H264 => parse_h264_sps_dimensions(raw),
        VideoCodecKind::Hevc => parse_hevc_sps_dimensions(raw),
        VideoCodecKind::Av1 => None,
    }
}

/// 解析带 1 字节 NAL 头的 H.264 SPS，返回扣除裁剪偏移后的 `(width, height)`。
///
/// 约束：任何越界读取、非法值或计算结果不在 `1..=16384` 内都返回 `None`，绝不 panic。
pub fn parse_h264_sps_dimensions(nal_with_header: &[u8]) -> Option<(u32, u32)> {
    if nal_with_header.len() < 4 || nal_with_header[0] & 0x1F != 7 {
        return None;
    }
    let rbsp = strip_emulation_prevention(&nal_with_header[1..]);
    let mut r = BitReader::new(&rbsp);
    let profile_idc = r.read_bits(8)?;
    r.skip_bits(16)?; // constraint_set flags + reserved + level_idc
    r.read_ue()?; // seq_parameter_set_id

    let mut chroma_format_idc = 1u32;
    let mut separate_colour_plane = false;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = r.read_ue()?;
        if chroma_format_idc > 3 {
            return None;
        }
        if chroma_format_idc == 3 {
            separate_colour_plane = r.read_bit()?;
        }
        r.read_ue()?; // bit_depth_luma_minus8
        r.read_ue()?; // bit_depth_chroma_minus8
        r.read_bit()?; // qpprime_y_zero_transform_bypass_flag
        if r.read_bit()? {
            let list_count = if chroma_format_idc == 3 { 12 } else { 8 };
            for idx in 0..list_count {
                if r.read_bit()? {
                    skip_h264_scaling_list(&mut r, if idx < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    r.read_ue()?; // log2_max_frame_num_minus4
    match r.read_ue()? {
        0 => {
            r.read_ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.read_bit()?; // delta_pic_order_always_zero_flag
            r.read_se()?; // offset_for_non_ref_pic
            r.read_se()?; // offset_for_top_to_bottom_field
            let cycle = r.read_ue()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                r.read_se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    r.read_ue()?; // max_num_ref_frames
    r.read_bit()?; // gaps_in_frame_num_value_allowed_flag
    let width_mbs = r.read_ue()?.checked_add(1)?;
    let height_map_units = r.read_ue()?.checked_add(1)?;
    let frame_mbs_only = r.read_bit()?;
    if !frame_mbs_only {
        r.read_bit()?; // mb_adaptive_frame_field_flag
    }
    r.read_bit()?; // direct_8x8_inference_flag
    let field_factor = if frame_mbs_only { 1 } else { 2 };
    let coded_w = width_mbs.checked_mul(16)?;
    let coded_h = height_map_units
        .checked_mul(16)?
        .checked_mul(field_factor)?;

    let (mut crop_w, mut crop_h) = (0u32, 0u32);
    if r.read_bit()? {
        let (left, right, top, bottom) = (r.read_ue()?, r.read_ue()?, r.read_ue()?, r.read_ue()?);
        let chroma_array_type = if separate_colour_plane {
            0
        } else {
            chroma_format_idc
        };
        let (unit_x, unit_y) = match chroma_array_type {
            1 => (2, 2 * field_factor),
            2 => (2, field_factor),
            _ => (1, field_factor),
        };
        crop_w = left.checked_add(right)?.checked_mul(unit_x)?;
        crop_h = top.checked_add(bottom)?.checked_mul(unit_y)?;
    }
    finalize_dimensions(coded_w, coded_h, crop_w, crop_h)
}

/// 解析带 2 字节 NAL 头的 HEVC SPS，返回扣除 conformance window 后的 `(width, height)`。
///
/// 约束：只解析到 `conformance_window` 为止，不碰后续 VUI，降低对编码器私有扩展的敏感度。
pub fn parse_hevc_sps_dimensions(nal_with_header: &[u8]) -> Option<(u32, u32)> {
    if nal_with_header.len() < 4 || (nal_with_header[0] >> 1) & 0x3F != 33 {
        return None;
    }
    let rbsp = strip_emulation_prevention(&nal_with_header[2..]);
    let mut r = BitReader::new(&rbsp);
    r.skip_bits(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = r.read_bits(3)?;
    r.skip_bits(1)?; // sps_temporal_id_nesting_flag
    skip_hevc_profile_tier_level(&mut r, max_sub_layers_minus1)?;
    r.read_ue()?; // sps_seq_parameter_set_id
    let chroma_format_idc = r.read_ue()?;
    if chroma_format_idc > 3 {
        return None;
    }
    let separate_colour_plane = chroma_format_idc == 3 && r.read_bit()?;
    let coded_w = r.read_ue()?;
    let coded_h = r.read_ue()?;
    let (mut crop_w, mut crop_h) = (0u32, 0u32);
    if r.read_bit()? {
        let (left, right, top, bottom) = (r.read_ue()?, r.read_ue()?, r.read_ue()?, r.read_ue()?);
        let chroma_array_type = if separate_colour_plane {
            0
        } else {
            chroma_format_idc
        };
        let (sub_w, sub_h) = match chroma_array_type {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        crop_w = left.checked_add(right)?.checked_mul(sub_w)?;
        crop_h = top.checked_add(bottom)?.checked_mul(sub_h)?;
    }
    finalize_dimensions(coded_w, coded_h, crop_w, crop_h)
}

/// 统一校验编码尺寸减去裁剪量后的合法性。
fn finalize_dimensions(coded_w: u32, coded_h: u32, crop_w: u32, crop_h: u32) -> Option<(u32, u32)> {
    let w = coded_w.checked_sub(crop_w)?;
    let h = coded_h.checked_sub(crop_h)?;
    ((1..=MAX_DIMENSION).contains(&w) && (1..=MAX_DIMENSION).contains(&h)).then_some((w, h))
}

/// 跳过 H.264 `scaling_list()` 语法，仅推进比特游标。
fn skip_h264_scaling_list(r: &mut BitReader<'_>, size: usize) -> Option<()> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            let delta = i64::from(r.read_se()?);
            next = (last + delta + 256).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// 跳过 HEVC `profile_tier_level(1, max_sub_layers_minus1)`。
fn skip_hevc_profile_tier_level(r: &mut BitReader<'_>, max_sub_layers_minus1: u32) -> Option<()> {
    // general_profile_space..general_reserved（88 bit）+ general_level_idc（8 bit）
    r.skip_bits(96)?;
    let mut profile_present = [false; 8];
    let mut level_present = [false; 8];
    let sub_layers = max_sub_layers_minus1.min(7) as usize;
    for idx in 0..sub_layers {
        profile_present[idx] = r.read_bit()?;
        level_present[idx] = r.read_bit()?;
    }
    if sub_layers > 0 {
        r.skip_bits(2 * (8 - sub_layers))?; // reserved_zero_2bits
    }
    for idx in 0..sub_layers {
        if profile_present[idx] {
            r.skip_bits(88)?;
        }
        if level_present[idx] {
            r.skip_bits(8)?;
        }
    }
    Some(())
}

/// 去除 `00 00 03` 防竞争字节，得到 RBSP。
fn strip_emulation_prevention(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0usize;
    for &byte in data {
        if zeros >= 2 && byte == 0x03 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// 大端比特读取器（支持 Exp-Golomb `ue(v)` / `se(v)`）。
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// 读取单个比特，越界返回 `None`。
    fn read_bit(&mut self) -> Option<bool> {
        let byte = *self.data.get(self.pos / 8)?;
        let bit = (byte >> (7 - (self.pos % 8))) & 1;
        self.pos += 1;
        Some(bit == 1)
    }

    /// 读取最多 32 比特无符号整数。
    fn read_bits(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count.min(32) {
            value = (value << 1) | u32::from(self.read_bit()?);
        }
        Some(value)
    }

    /// 跳过指定比特数（先做边界检查，避免逐位循环）。
    fn skip_bits(&mut self, count: usize) -> Option<()> {
        let next = self.pos.checked_add(count)?;
        if next > self.data.len() * 8 {
            return None;
        }
        self.pos = next;
        Some(())
    }

    /// 读取无符号 Exp-Golomb；前导零超过 31 视为损坏流。
    fn read_ue(&mut self) -> Option<u32> {
        let mut leading_zeros = 0u32;
        while !self.read_bit()? {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return None;
            }
        }
        let suffix = self.read_bits(leading_zeros)?;
        ((1u64 << leading_zeros) - 1 + u64::from(suffix))
            .try_into()
            .ok()
    }

    /// 读取有符号 Exp-Golomb。
    fn read_se(&mut self) -> Option<i32> {
        let k = i64::from(self.read_ue()?);
        let value = if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) };
        i32::try_from(value).ok()
    }
}
