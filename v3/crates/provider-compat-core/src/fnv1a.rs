pub(crate) fn hash64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

pub(crate) fn hex64(bytes: &[u8]) -> String {
    format!("{:016x}", hash64(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p5_ws2_fnv1a_known_vectors() {
        assert_eq!(hex64(b""), "cbf29ce484222325");
        assert_eq!(hex64(b"a"), "af63dc4c8601ec8c");
        assert_eq!(hex64(b"foobar"), "85944171f73967e8");
    }
}
