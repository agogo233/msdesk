// @author kongweiguang
// 浏览器纯 JS 核心模块离线单元测试（Node.js `node --test`）：
// 覆盖 Annex-B 切分、`avcC`/`hvcC` 构造、4 字节长度前缀打包与 `64 KiB` 流式大文件切片。

import assert from "node:assert/strict";
import test from "node:test";

import {
  buildAvcConfig,
  buildHevcConfig,
  packLengthPrefixedNalus,
  splitAnnexBNalus,
} from "../web/media_codec.js";
import { STREAM_CHUNK_BYTES, readFileIn64KiBChunks } from "../web/files.js";

test("splitAnnexBNalus 与 buildAvcConfig 解析 3/4 字节起始码并构造 avcC", () => {
  const sps = new Uint8Array([0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9]);
  const pps = new Uint8Array([0x68, 0xee, 0x3c, 0x80]);
  const idr = new Uint8Array([0x65, 0x88, 0x84, 0x21, 0xaa]);

  const annexB = new Uint8Array([
    0x00, 0x00, 0x00, 0x01, ...sps,
    0x00, 0x00, 0x01, ...pps,
    0x00, 0x00, 0x00, 0x01, ...idr,
  ]);
  const nalus = splitAnnexBNalus(annexB);
  assert.equal(nalus.length, 3);
  assert.deepEqual(Array.from(nalus[0]), Array.from(sps));
  assert.deepEqual(Array.from(nalus[1]), Array.from(pps));
  assert.deepEqual(Array.from(nalus[2]), Array.from(idr));

  const avc = buildAvcConfig(nalus[0], nalus[1]);
  assert.equal(avc.codec, "avc1.64002a");
  assert.equal(avc.description[0], 1);
  assert.equal(avc.description[4], 0xff);
  assert.equal(avc.description.length, 11 + sps.length + pps.length);

  const packed = packLengthPrefixedNalus([nalus[2]]);
  const dv = new DataView(packed.buffer);
  assert.equal(dv.getUint32(0, false), idr.length);
  assert.deepEqual(Array.from(packed.subarray(4)), Array.from(idr));
});

test("buildHevcConfig 从 HEVC SPS RBSP 提取真实 profile_tier_level 与 hvcC", () => {
  const vps = new Uint8Array([0x40, 0x01, 0x0c, 0x01]);
  // 2B NALU header + 1B vps/sublayers + 12B general_profile_tier_level (Main, L5.1=153)
  const sps = new Uint8Array([
    0x42, 0x01, 0x01,
    0x01, 0x60, 0x00, 0x00, 0x00,
    0x90, 0x00, 0x00, 0x00, 0x00, 0x00,
    153, 0xa0,
  ]);
  const pps = new Uint8Array([0x44, 0x01, 0xc1, 0x72]);

  const hevc = buildHevcConfig(vps, sps, pps);
  assert.equal(hevc.codec, "hvc1.1.6.L153.90");
  assert.equal(hevc.description[0], 1);
  assert.equal(hevc.description[12], 153);
  assert.equal(hevc.description[22], 3);
});

test("readFileIn64KiBChunks 严格按 64 KiB 稳定分片且支持断点续传偏移", async () => {
  const total = STREAM_CHUNK_BYTES * 3 + 777;
  const raw = new Uint8Array(total);
  for (let i = 0; i < total; i++) raw[i] = (i * 17) & 0xff;

  // 模拟浏览器不规则分块 ReadableStream（故意 100 KiB 与 13 KiB 混杂产出）
  const fakeFile = {
    size: total,
    slice(start) {
      const sub = raw.subarray(start);
      return {
        stream() {
          let pos = 0;
          const sizes = [100_000, 13_000, 70_000, 50_000];
          let si = 0;
          return new ReadableStream({
            pull(ctrl) {
              if (pos >= sub.length) return ctrl.close();
              const step = sizes[si++ % sizes.length];
              const end = Math.min(sub.length, pos + step);
              ctrl.enqueue(sub.subarray(pos, end));
              pos = end;
            },
          });
        },
      };
    },
    stream() {
      return this.slice(0).stream();
    },
  };

  const out = new Uint8Array(total);
  let count = 0;
  for await (const { offset, data } of readFileIn64KiBChunks(fakeFile, 0)) {
    assert.ok(data.byteLength > 0 && data.byteLength <= STREAM_CHUNK_BYTES);
    out.set(data, offset);
    count += 1;
  }
  assert.equal(count, 4);
  assert.deepEqual(out, raw);

  // 验证断点续传偏移（从 64 KiB 处继续）
  let resumedBytes = 0;
  for await (const { offset, data } of readFileIn64KiBChunks(fakeFile, STREAM_CHUNK_BYTES)) {
    assert.deepEqual(data, raw.subarray(offset, offset + data.byteLength));
    resumedBytes += data.byteLength;
  }
  assert.equal(resumedBytes, total - STREAM_CHUNK_BYTES);
});
