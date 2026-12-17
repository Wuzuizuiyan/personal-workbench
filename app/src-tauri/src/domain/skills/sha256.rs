//! SHA-256 小封装：统一走 `sha2` 成熟实现（精确锁版 `=0.10.9`）。
//!
//! 本模块只保留 `sha256_hex` 一个调用面；base/history/journal/指纹都经它，
//! 避免各调用点自行选择摘要算法或手写轮函数。依赖由主 agent 合并共享 Cargo 改动。

use sha2::{Digest, Sha256};

/// 计算 SHA-256，返回 64 位小写十六进制串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", *b))
        .collect::<Vec<_>>()
        .join("")
}

/// 计算 UTF-8 文本的 SHA-256（语义化别名，调用点可读性更好）。
pub fn sha256_text(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{sha256_hex, sha256_text};

    #[test]
    fn known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn block_boundary_lengths_are_distinct_and_stable() {
        // 55/56/64 字节分别踩到「单组可容纳 / 需要第二组 / 恰好整组」三个边界
        let a = sha256_hex(&[b'a'; 55]);
        let b = sha256_hex(&[b'a'; 56]);
        let c = sha256_hex(&[b'a'; 64]);
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_eq!(sha256_hex(&[b'a'; 64]), c);
        assert_eq!(sha256_text("abc"), sha256_hex("abc".as_bytes()));
    }
}
