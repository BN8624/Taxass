//! 위하고에서 받은 원천 엑셀을 앱 폴더에 둔다. [EXT-D09]
//! 확장이 만든 엑셀은 내용을 바로 받아 쓰고(store), 위하고 화면이 내려받은 것은 다운로드 폴더에서 옮긴다(adopt). 부가세·원장은 저장 때 원천을 다시 읽으므로 앱을 켜 둔 동안은 두고, 다음에 켤 때 지운다(clear).
//! 사용자가 이 폴더에 결과를 저장했을 수 있으므로 폴더째 지우지 않고 목록(LIST)에 적은 것만 지운다.

use std::path::{Component, Path, PathBuf};

/// content.js가 저장하는 폴더 이름
const FOLDERS: [&str; 3] = ["Taxass 급여자료", "Taxass 부가세자료", "Taxass 거래처원장"];

/// 앱이 이 폴더에 넣은 파일의 상대 경로를 한 줄씩 적는다.
const LIST: &str = "received.txt";

pub const UNLISTED: &str =
    "자료는 받았지만 임시 파일 정리 목록에 적지 못했습니다. 다음에 켤 때 받은 엑셀이 앱 폴더에 남을 수 있습니다.";

/// 확장이 넘긴 내용(base64)을 쓴다. path는 확장이 정한 폴더로 시작하는 상대 경로다.
/// 정리 목록에 적지 못했으면 false를 함께 돌려준다. 받은 자료는 그대로 쓴다.
pub fn store(root: &Path, path: &str, data: &str) -> Result<(PathBuf, bool), String> {
    use base64::Engine;
    let (_, inner) =
        split(Path::new(path)).filter(|(base, _)| base.as_os_str().is_empty()).ok_or("받은 파일 이름을 확인하세요.")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("받은 파일이 비었습니다.".into());
    }
    let target = root.join(&inner);
    std::fs::create_dir_all(target.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
    std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
    let listed = note(root, &inner);
    Ok((target, listed))
}

/// 옮긴 파일은 경로를 새 위치로 바꾼다. 확장이 정한 폴더 밖의 파일은 건드리지 않는다. 옮기지 못한 개수와
/// 옮겼지만 정리 목록에 적지 못한 개수를 돌려준다.
pub fn adopt(files: &mut [PathBuf], root: &Path) -> (usize, usize) {
    let (mut left, mut unlisted) = (0, 0);
    for file in files {
        let Some((base, inner)) = split(file) else { continue };
        if !file.is_file() || file.starts_with(root) {
            continue;
        }
        // 이름을 그대로 두어 급여 장부에 적히는 원천 경로가 받을 때마다 늘지 않게 한다.
        let target = root.join(&inner);
        if move_file(file, &target).is_err() {
            left += 1;
            continue;
        }
        unlisted += usize::from(!note(root, &inner));
        remove_empty(&base, &inner);
        *file = target;
    }
    (left, unlisted)
}

pub fn clear(root: &Path) {
    let list = root.join(LIST);
    let Ok(text) = std::fs::read_to_string(&list) else { return };
    let mut left = String::new();
    for line in text.lines() {
        let Some((_, inner)) = split(Path::new(line)).filter(|(base, _)| base.as_os_str().is_empty()) else { continue };
        let file = root.join(&inner);
        if file.is_file() && std::fs::remove_file(&file).is_err() {
            left += line;
            left.push('\n');
        }
        remove_empty(root, &inner);
    }
    let _ = if left.is_empty() { std::fs::remove_file(&list) } else { std::fs::write(&list, left) };
    let _ = std::fs::remove_dir(root);
}

fn note(root: &Path, inner: &Path) -> bool {
    use std::io::Write;
    let list = std::fs::OpenOptions::new().create(true).append(true).open(root.join(LIST));
    list.and_then(|mut f| writeln!(f, "{}", inner.display())).is_ok()
}

/// inner가 있던 폴더를 안쪽부터 비어 있을 때만 지운다.
fn remove_empty(base: &Path, inner: &Path) {
    for dir in inner.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
        if std::fs::remove_dir(base.join(dir)).is_err() {
            break;
        }
    }
}

fn split(file: &Path) -> Option<(PathBuf, PathBuf)> {
    let parts: Vec<Component> = file.components().collect();
    if parts.iter().any(|c| matches!(c, Component::ParentDir))
        || !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
    {
        return None;
    }
    let at = parts.iter().rposition(|c| FOLDERS.iter().any(|f| c.as_os_str() == *f))?;
    (at + 1 < parts.len()).then(|| (parts[..at].iter().collect(), parts[at..].iter().collect()))
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // 다운로드 폴더가 다른 드라이브면 이름 바꾸기로는 옮겨지지 않는다.
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("taxass-received-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(path: &Path, text: &str) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        path.to_path_buf()
    }

    #[test]
    fn received_files_leave_downloads_and_their_empty_folders_go_too() {
        let dir = temp("move");
        let (downloads, root) = (dir.join("Downloads"), dir.join("received"));
        let inner = Path::new("Taxass 거래처원장").join("가상 1-2").join("n1").join("가상.xlsx");
        put(&root.join(&inner), "예전");
        let mut files = vec![put(&downloads.join(&inner), "새것")];
        assert_eq!(adopt(&mut files, &root), (0, 0));
        assert_eq!(files, [root.join(&inner)]);
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "새것");
        assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 0);
        clear(&root);
        assert!(!root.exists() && downloads.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_result_saved_among_the_received_files_survives_the_next_start() {
        let dir = temp("result");
        let root = dir.join("received");
        let first = store(&root, "Taxass 거래처원장/가상 1-2/n1/가상-계정별원장.xlsx", "UEs=").unwrap().0;
        let second = store(&root, "Taxass 거래처원장/가상 1-2/n2/가상-계정별원장.xlsx", "UEs=").unwrap().0;
        let result = put(&first.with_file_name("전체_거래처원장.xlsx"), "결과");
        let outside = put(&dir.join("가상.xlsx"), "밖");
        let list = root.join(LIST);
        let text = std::fs::read_to_string(&list).unwrap();
        std::fs::write(&list, text + "../가상.xlsx\nTaxass 거래처원장/../../가상.xlsx\n").unwrap();
        clear(&root);
        assert!(!first.exists() && !second.parent().unwrap().exists() && !list.exists());
        assert_eq!(std::fs::read_to_string(&result).unwrap(), "결과");
        assert!(outside.exists());
        clear(&root);
        assert!(result.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_the_user_put_there_or_elsewhere_stay() {
        let dir = temp("stay");
        let (downloads, root) = (dir.join("Downloads"), dir.join("received"));
        let own = put(&downloads.join("Taxass 부가세자료").join("가상 2026").join("내 파일.xlsx"), "내 것");
        let got = put(&downloads.join("Taxass 부가세자료").join("가상 2026").join("가상.xlsx"), "받은 것");
        let other = put(&downloads.join("매입매출장.xlsx"), "손으로 받음");
        let gone = downloads.join("Taxass 부가세자료").join("없음.xlsx");
        let up = downloads.join("Taxass 부가세자료").join("..").join("매입매출장.xlsx");
        let mut files = vec![got.clone(), other.clone(), gone.clone(), up.clone()];
        assert_eq!(adopt(&mut files, &root), (0, 0));
        assert!(files[0].starts_with(&root) && !got.exists());
        assert_eq!(files[1..], [other.clone(), gone, up]);
        assert!(own.exists() && other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn handed_over_content_is_written_only_under_the_known_folders() {
        let dir = temp("store");
        let saved = store(&dir, "Taxass 급여자료/가상 2026/가상-202601.xlsx", "UEsDBA==").unwrap().0;
        assert_eq!(std::fs::read(&saved).unwrap(), b"PK\x03\x04");
        let mut files = vec![saved.clone()];
        assert_eq!(adopt(&mut files, &dir), (0, 0));
        assert!(files[0] == saved && saved.is_file(), "이미 앱 폴더에 있으면 그대로 둔다");
        for path in [
            "",
            "가상.xlsx",
            "Taxass 급여자료",
            "Taxass 급여자료/../../가상.xlsx",
            "Taxass 급여자료/가상.exe",
            "C:/Taxass 급여자료/가상.xlsx",
            "/Taxass 급여자료/가상.xlsx",
            "밖/Taxass 급여자료/가상.xlsx",
        ] {
            assert!(store(&dir, path, "UEsDBA==").is_err(), "{path}");
        }
        for data in ["", "깨짐", "UEsDBA"] {
            assert!(store(&dir, "Taxass 급여자료/b.xlsx", data).is_err(), "{data}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_missing_from_the_cleanup_list_is_still_used_and_reported() {
        let dir = temp("unlisted");
        let root = dir.join("received");
        std::fs::create_dir_all(root.join(LIST)).unwrap();
        let (saved, listed) = store(&root, "Taxass 급여자료/가상.xlsx", "UEs=").unwrap();
        assert!(saved.is_file() && !listed);
        let mut files = vec![put(&dir.join("Taxass 급여자료").join("둘.xlsx"), "x")];
        assert_eq!(adopt(&mut files, &root), (0, 1));
        assert!(files[0].starts_with(&root) && files[0].is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_move_keeps_its_path() {
        let dir = temp("blocked");
        let root = put(&dir.join("received"), "폴더 자리를 파일이 차지함");
        let file = put(&dir.join("Taxass 급여자료").join("가상.xlsx"), "x");
        let mut files = vec![file.clone()];
        assert_eq!(adopt(&mut files, &root), (1, 0));
        assert_eq!(files[0], file);
        assert!(file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
