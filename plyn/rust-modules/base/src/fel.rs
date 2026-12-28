//! Whether this install keeps a Dolby Vision Profile 7 film's full enhancement layer (FEL): it does
//! when the FEL parser is packaged beside the executable (`src/fel.c` puts it in the pipeline).
//! Without the file every Profile 7 is converted to 8.1, as upstream does.
use std::sync::OnceLock;

pub const PLUGIN: &str = "libgstdovifel.so";

/// `plxnative-nofel` turns it off for a comparison.
pub fn kept() -> bool {
    static KEPT: OnceLock<bool> = OnceLock::new();
    *KEPT.get_or_init(|| crate::paths::app_dir().join(PLUGIN).is_file() && !crate::devtrig::flag("nofel"))
}
