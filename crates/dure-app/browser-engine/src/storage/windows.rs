// Windows returns a read/write handle with the private access list set at creation.
pub(super) use dure_private_files::create_private_file as create_read_write;
