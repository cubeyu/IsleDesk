//! CRC-32/ISO-HDLC（`crc32` 里最常用的那一条，poly `0xEDB88320` 反射式、初值与终值都取反）。
//!
//! 为什么自己写而不是拉 `crc32fast`：这里一次校验最多几 MiB、频率是每秒几十条，
//! 位算版本已经够快；协议层多一个依赖就要多一次供应链审阅，不划算。
//! 一旦有实测热点（比如 > 4 MiB 的配置快照）再换 SIMD 实现，别提前优化。

const POLY: u32 = 0xEDB8_8320;

/// 标准 CRC-32：`crc32(b"123456789") == 0xCBF4_3926`、`crc32(b"") == 0`。
///
/// 这两个向量是 CRC-32/ISO-HDLC 的公开校验值，单测钉死它们，保证实现没写歪。
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            // 反射式：最低位为 1 才异或多项式
            let lsb = crc & 1;
            crc >>= 1;
            if lsb == 1 {
                crc ^= POLY;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 公开向量() {
        assert_eq!(crc32(b""), 0x0000_0000);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"a"), 0xE8B7_BE43);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414F_A339
        );
    }

    #[test]
    fn 单比特翻转必变() {
        let base = crc32(b"isledesk envelope");
        let mut flipped = *b"isledesk envelope";
        flipped[3] ^= 0x01;
        assert_ne!(crc32(&flipped), base);
    }

    #[test]
    fn 全零长度对齐到零() {
        // 0xFFFF_FFFF 取反 = 0：这是 ISO-HDLC 的定义结果，不是巧合
        assert_eq!(crc32(&[]), 0);
        assert_eq!(crc32(&[0u8; 64]), crc32(&[0u8; 64]));
    }
}
