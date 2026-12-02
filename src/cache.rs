use std::path::PathBuf;

/// Root of the per-user cache Muramasa owns.
///
/// One owner for the location so every runtime asset -- bundled fonts today,
/// installed icons next -- lands under the same directory and honours the same
/// platform conventions.
pub fn cache_root() -> PathBuf { kutility::fs::FileDir::cache_dir("muramasa").unwrap_or_else(|_| std::env::temp_dir().join("muramasa")) }
