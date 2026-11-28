# Content hashes use FNV-1a, not DefaultHasher

Vitric hashes file bytes to recognize its own writes, to name the recovery folder of a vault, and to store the disk version that a recovery copy started from. Recovery copies stay on disk across app updates. `std::hash::DefaultHasher` does not promise the same value across Rust versions, so a new build could fail to find or compare old copies. Vitric uses its own 64-bit FNV-1a (`vitric_vault::content_hash`), which never changes.

**Consequences**
- A change of the hash function makes Vitric lose track of the recovery copies of older builds. Do not change it without a migration.
- FNV-1a is not a cryptographic hash. Vitric uses it only to detect changes, never for security.
