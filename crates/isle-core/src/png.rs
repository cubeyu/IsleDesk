//! 手写 PNG 编码器（无外部依赖）。
//!
//! spike/suite-b 出图不引 `image` / `png` 这类 crates.io 依赖（离线 registry 不可靠，
//! `Cargo.lock` 不许加新条目），这里只实现本仓库用到的子集：
//! - 8-bit RGBA（颜色类型 6），无隔行；
//! - zlib **stored** 块（BTYPE=00，不压缩），单块 ≤ 65535 字节；
//! - CRC32（chunk）与 Adler32（zlib 校验）都按标准表算。
//!
//! 输入是 BGRA 预乘位图（与 [`crate::paint::Canvas`] 同布局），落盘前解预乘成
//! 直色 RGBA。最终合成画面以壁纸为底，整屏不透明，解预乘只做形式正确。

const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for n in 0..256u32 {
        let mut c = n;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        table[n as usize] = c;
    }
    table
}

fn crc32(data: &[u8]) -> u32 {
    let table = crc32_table();
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    const MOD: u32 = 65521;
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, typ: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(typ);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(typ);
    crc_buf.extend_from_slice(data);
    let c = crc32(&crc_buf);
    out.extend_from_slice(&c.to_be_bytes());
}

/// 把 BGRA 预乘位图编码成 PNG 字节。`px` 长度必须等于 `w * h`。
pub fn encode_bgra(px: &[u32], w: usize, h: usize) -> Vec<u8> {
    // 直色 RGBA 行缓冲：每行前加一个 filter 字节（0 = 无过滤）。
    let stride = w * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let p = px[y * w + x];
            let b = (p & 0xFF) as f32;
            let g = ((p >> 8) & 0xFF) as f32;
            let r = ((p >> 16) & 0xFF) as f32;
            let a: u8 = ((p >> 24) & 0xFF) as u8;
            let af = a as f32 / 255.0;
            // 解预乘：预乘分量 = 直色 × alpha；alpha=0 时直色记 0。
            let straight = |v: f32| -> u8 {
                if a == 0u8 { 0 } else { (v / af).clamp(0.0, 255.0).round() as u8 }
            };
            raw.push(straight(r));
            raw.push(straight(g));
            raw.push(straight(b));
            raw.push(a as u8);
        }
    }

    let mut out = Vec::with_capacity(raw.len() + 64);
    out.extend_from_slice(&PNG_SIG);

    // IHDR
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.push(8); // 位深
    ihdr.push(6); // RGBA
    ihdr.push(0); // 压缩
    ihdr.push(0); // 过滤
    ihdr.push(0); // 无隔行
    chunk(&mut out, b"IHDR", &ihdr);

    // IDAT：zlib 头 + stored 块 + Adler32 尾校验。
    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.push(0x78);
    zlib.push(0x01);

    let mut offset = 0;
    while offset < raw.len() {
        let remaining = raw.len() - offset;
        let block_len = remaining.min(65535);
        let final_block = offset + block_len >= raw.len();
        // 块头 1 字节：BFINAL(1 bit) + BTYPE(2 bits, 00=stored) + 5 位保留。
        zlib.push(if final_block { 0x01 } else { 0x00 });
        let len = block_len as u16;
        let nlen = !len;
        zlib.push((len & 0xFF) as u8);
        zlib.push((len >> 8) as u8);
        zlib.push((nlen & 0xFF) as u8);
        zlib.push((nlen >> 8) as u8);
        zlib.extend_from_slice(&raw[offset..offset + block_len]);
        offset += block_len;
    }
    let checksum = adler32(&raw);
    zlib.extend_from_slice(&checksum.to_be_bytes());

    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_and_chunks_present() {
        let png = encode_bgra(&[0xFF_FF_80_40u32; 4], 2, 2);
        assert_eq!(&png[0..8], &PNG_SIG);
        // 末尾必须是 IEND chunk（长度 0 + 类型 + CRC）。
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn adler32_known_vector() {
        // "Wikipedia" 的 Adler32 = 0x11E60398
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn round_trip_size_matches() {
        let w = 16usize;
        let h = 12usize;
        let px = vec![0xFF_20_30_40u32; w * h];
        let png = encode_bgra(&px, w, h);
        // IHDR 里的宽高要对得上。
        let ihdr_len = u32::from_be_bytes(png[8..12].try_into().unwrap()) as usize;
        let data = &png[16..16 + ihdr_len];
        assert_eq!(u32::from_be_bytes(data[0..4].try_into().unwrap()) as usize, w);
        assert_eq!(u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize, h);
    }
}
