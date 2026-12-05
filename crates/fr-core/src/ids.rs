//! App user id helpers and object id generation.
//!
//! `ids.ts` calls `crypto.getRandomValues`, which is I/O the core must not do. [`new_id`] takes the
//! random bytes as an input instead; the adapter that owns the runtime supplies them.

/// Prefix of the anonymous app user ids the SDKs generate.
pub const ANON_PREFIX: &str = "$RCAnonymousID:";

/// Whether an app user id is an SDK-generated anonymous id.
pub fn is_anonymous(id: &str) -> bool {
    id.starts_with(ANON_PREFIX)
}

const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// A short id with a prefix (e.g. `ofrng1a2b3c4d5e`), from caller-supplied random bytes.
///
/// `ids.ts`'s `newId(prefix, len)` maps one random byte per character through `b % 36` to base 36.
/// Only the first `len` bytes are used; if fewer are supplied the id is correspondingly shorter
/// rather than padded or panicking.
pub fn new_id(prefix: &str, len: usize, random: &[u8]) -> String {
    let mut out = String::with_capacity(prefix.len() + len);
    out.push_str(prefix);
    for byte in random.iter().take(len) {
        // `byte % 36` is at most 35, so the index is always in bounds.
        out.push(BASE36[(byte % 36) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_anonymous_ids() {
        assert!(is_anonymous(
            "$RCAnonymousID:0123456789abcdef0123456789abcdef"
        ));
        assert!(!is_anonymous("user-1"));
        assert!(!is_anonymous("rcanonymousid:abc"));
    }

    #[test]
    fn builds_base36_ids_from_supplied_bytes() {
        // 0, 1, 35, 36, 255 map to 0, 1, z, 0, 3.
        assert_eq!(new_id("ofrng", 5, &[0, 1, 35, 36, 255]), "ofrng01z03");
        assert_eq!(new_id("", 3, &[10, 11, 12]), "abc");
        assert_eq!(new_id("p_", 10, &[7; 10]), "p_7777777777");
    }

    #[test]
    fn uses_at_most_len_bytes() {
        assert_eq!(new_id("x", 2, &[1, 2, 3, 4]), "x12");
        assert_eq!(new_id("x", 4, &[1, 2]), "x12");
    }
}
