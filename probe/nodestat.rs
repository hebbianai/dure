//! Throwaway: prints what Dure counts for each path given.
fn main() {
    for path in std::env::args_os().skip(1) {
        let s = dure_backend_client::FileState::of(&dure_private_files::Entry::at(std::path::Path::new(&path)).unwrap());
        println!("{} {} {} {}:{} {}:{}", s.device, s.inode, s.size, s.modified_seconds, s.modified_nanoseconds, s.changed_seconds, s.changed_nanoseconds);
    }
}
