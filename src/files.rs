//! 파일 저장에서 함께 쓰는 안전장치.

use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// 임시 파일에 다 쓴 뒤 바꿔치기한다.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "파일 이름이 없습니다"))?
        .to_os_string();
    name.push(".tmp");
    let temporary = path.with_file_name(name);
    let result = File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// 덮어쓰기 전의 원본을 `.bak`으로 남긴다. 이미 있는 백업은 그대로 둔다.
/// 새로 만들었으면 참.
pub fn backup(path: &Path) -> io::Result<bool> {
    let mut backup = path.as_os_str().to_os_string();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    if !path.exists() || backup.exists() {
        return Ok(false);
    }
    std::fs::copy(path, backup)?;
    Ok(true)
}
