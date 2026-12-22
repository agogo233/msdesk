// @author kongweiguang
// 纯 JS Annex-B 码流解析与 ISO/IEC 14496-15 `avcC` / `hvcC` 构造器（零 DOM 依赖，可直接在 Node 单测）。

/**
 * 将 Annex-B 码流（`00 00 01` 或 `00 00 00 01` 起始码）无拷贝切分为裸 NALU 视图列表。
 */
export function splitAnnexBNalus(bytes) {
  const nalus = [];
  const len = bytes.length;

  function findStartCode(from) {
    for (let p = from; p + 2 < len; p++) {
      if (bytes[p] === 0 && bytes[p + 1] === 0) {
        if (bytes[p + 2] === 1) return { pos: p, scLen: 3 };
        if (p + 3 < len && bytes[p + 2] === 0 && bytes[p + 3] === 1) {
          return { pos: p, scLen: 4 };
        }
      }
    }
    return null;
  }

  let cur = findStartCode(0);
  while (cur) {
    const start = cur.pos + cur.scLen;
    const next = findStartCode(start);
    const end = next ? next.pos : len;
    if (end > start) nalus.push(bytes.subarray(start, end));
    cur = next;
  }
  return nalus;
}

/**
 * 字节级比较两个参数集是否一致，避免参数未变时无谓重置硬件解码器。
 */
export function bytesEqual(a, b) {
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

/**
 * 去除 NALU 中的防竞争字节（`00 00 03` → `00 00`），提取头部 RBSP 字节。
 */
export function stripEmulationPrevention(bytes, maxOut = 32) {
  const out = [];
  for (let i = 0; i < bytes.length && out.length < maxOut; i++) {
    if (i >= 2 && bytes[i] === 0x03 && bytes[i - 1] === 0x00 && bytes[i - 2] === 0x00) {
      continue;
    }
    out.push(bytes[i]);
  }
  return new Uint8Array(out);
}

/**
 * 由 H.264 SPS / PPS 构造 ISO/IEC 14496-15 `avcC` 描述记录及 RFC 6381 codec 字符串。
 */
export function buildAvcConfig(sps, pps) {
  const profile = sps.length > 1 ? sps[1] : 0x64;
  const compat = sps.length > 2 ? sps[2] : 0x00;
  const level = sps.length > 3 ? sps[3] : 0x2a;
  const hex2 = (n) => n.toString(16).padStart(2, "0");
  const codec = `avc1.${hex2(profile)}${hex2(compat)}${hex2(level)}`;

  const desc = new Uint8Array(11 + sps.length + pps.length);
  let o = 0;
  desc[o++] = 1;
  desc[o++] = profile;
  desc[o++] = compat;
  desc[o++] = level;
  desc[o++] = 0xff; // 4-byte NALU length prefix
  desc[o++] = 0xe1; // 1 SPS
  desc[o++] = (sps.length >> 8) & 0xff;
  desc[o++] = sps.length & 0xff;
  desc.set(sps, o);
  o += sps.length;
  desc[o++] = 1; // 1 PPS
  desc[o++] = (pps.length >> 8) & 0xff;
  desc[o++] = pps.length & 0xff;
  desc.set(pps, o);
  return { codec, description: desc };
}

/**
 * 由 HEVC VPS / SPS / PPS 构造 ISO/IEC 14496-15 `hvcC` 记录并从 SPS RBSP 提取真实 `profile_tier_level`。
 */
export function buildHevcConfig(vps, sps, pps) {
  const arrays = [
    { type: 32, data: vps },
    { type: 33, data: sps },
    { type: 34, data: pps },
  ];
  let total = 23;
  for (const a of arrays) total += 5 + a.data.length;
  const desc = new Uint8Array(total);
  desc[0] = 1;

  let profileSpace = 0;
  let tierFlag = 0;
  let profileIdc = 1;
  let compatFlags = new Uint8Array([0x60, 0x00, 0x00, 0x00]);
  let constraintFlags = new Uint8Array([0x90, 0x00, 0x00, 0x00, 0x00, 0x00]);
  let levelIdc = 153;

  if (sps && sps.length > 14) {
    const rbsp = stripEmulationPrevention(sps.subarray(2), 20);
    if (rbsp.length >= 13) {
      const p0 = rbsp[1];
      profileSpace = (p0 >> 6) & 0x03;
      tierFlag = (p0 >> 5) & 0x01;
      profileIdc = p0 & 0x1f;
      compatFlags = rbsp.subarray(2, 6);
      constraintFlags = rbsp.subarray(6, 12);
      levelIdc = rbsp[12] || 153;
    }
  }

  desc[1] = ((profileSpace & 0x03) << 6) | ((tierFlag & 0x01) << 5) | (profileIdc & 0x1f);
  desc.set(compatFlags, 2);
  desc.set(constraintFlags, 6);
  desc[12] = levelIdc;
  desc[13] = 0xf0;
  desc[15] = 0xfc;
  desc[16] = 0xfd;
  desc[17] = 0xf8;
  desc[18] = 0xf8;
  desc[21] = 0x0f;
  desc[22] = arrays.length;

  let o = 23;
  for (const a of arrays) {
    desc[o++] = 0x80 | (a.type & 0x3f);
    desc[o++] = 0x00;
    desc[o++] = 0x01;
    desc[o++] = (a.data.length >> 8) & 0xff;
    desc[o++] = a.data.length & 0xff;
    desc.set(a.data, o);
    o += a.data.length;
  }

  const compatVal =
    ((compatFlags[0] << 24) | (compatFlags[1] << 16) | (compatFlags[2] << 8) | compatFlags[3]) >>> 0;
  let revCompat = 0;
  for (let i = 0; i < 32; i++) revCompat = (revCompat << 1) | ((compatVal >>> i) & 1);
  const compatHex = (revCompat >>> 0).toString(16).toUpperCase();
  const tierChar = tierFlag ? "H" : "L";
  let lastNonZero = 5;
  while (lastNonZero > 0 && constraintFlags[lastNonZero] === 0) lastNonZero--;
  const cParts = [];
  for (let i = 0; i <= lastNonZero; i++) cParts.push(constraintFlags[i].toString(16).toUpperCase());
  const codec = `hvc1.${profileIdc}.${compatHex}.${tierChar}${levelIdc}.${cParts.join(".")}`;
  return { codec, description: desc };
}

/**
 * 将片 NALU 列表打包为 4 字节大端长度前缀的 AVCC/HVCC 样本载荷。
 */
export function packLengthPrefixedNalus(slices) {
  let total = 0;
  for (const s of slices) total += 4 + s.length;
  const out = new Uint8Array(total);
  const dv = new DataView(out.buffer);
  let off = 0;
  for (const s of slices) {
    dv.setUint32(off, s.length, false);
    off += 4;
    out.set(s, off);
    off += s.length;
  }
  return out;
}
