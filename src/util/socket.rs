/// The longest path a unix socket address takes, less the terminating NUL.
pub(crate) const PATH_MAX: usize = 107;

pub(crate) fn base(
    runtime_dir: Option<std::path::PathBuf>,
    temp_dir: std::path::PathBuf,
    suffix_len: usize,
) -> std::path::PathBuf {
    runtime_dir
        .filter(|dir| dir.is_dir() && dir.as_os_str().len() + suffix_len <= PATH_MAX)
        .unwrap_or(temp_dir)
}
