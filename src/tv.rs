//! The television: the player's own program (`plyn/src/main.c`) calls this before it starts.
//! With no saved Luge storage beside the program it stays the player it was, waiting for the web app's orders.
extern crate plx_platform_webos; // `plex_run`, which main.c calls next

#[no_mangle]
pub extern "C" fn spool_pages() {
    let Some(file) = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("spool-storage.json"))) else { return };
    let Ok(seed) = std::fs::read_to_string(file) else { return };
    said();
    // An update replaces the program's folder, so what it keeps lives outside. The file beside the program is the start of it.
    let id = plx_base::paths::app_id();
    let reply = plx_platform_webos::system_model_and_sdk();
    // The core can open its store before main.c calls plex_run.
    plx_platform_webos::prepare_storage();
    let store = crate::store::Store::for_tv(std::path::Path::new("/media"), id, reply.as_deref(), &seed);
    crate::inside::begin(store)
}

/// What the pages say goes to a file beside the player's own log: the television keeps no program's output.
fn said() {
    use std::os::fd::AsRawFd;
    let dir = std::path::PathBuf::from("/tmp").join(plx_base::paths::app_id());
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(f) = std::fs::File::create(dir.join("said.txt")) { unsafe { libc::dup2(f.as_raw_fd(), 1) }; }
}
