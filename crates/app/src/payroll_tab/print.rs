use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

// 탐색기의 '인쇄'(ShellExecute print)는 활성 시트만 찍고, fullCalcOnLoad 때문에 닫을 때 저장을 묻는다.
// 새 Excel 프로세스를 숨겨 띄우므로 사용자가 열어 둔 Excel은 건드리지 않는다. 숨긴 시트는 PrintOut이 찍지 않는다.
// [PAY-D08]
#[cfg(any(windows, test))]
const SCRIPT: &str = "$ErrorActionPreference='Stop'; $x=$null; $b=$null; \
    try { $x=New-Object -ComObject Excel.Application; $x.Visible=$false; $x.DisplayAlerts=$false; \
    $b=$x.Workbooks.Open($env:TAXASS_PRINT,0,$true); if($b.Worksheets.Count -gt 1){ $b.Worksheets.Item('작성 안내').Visible=0 }; \
    [void]$b.PrintOut() } \
    catch { exit 1 } \
    finally { if($b){$b.Close($false)}; if($x){$x.Quit()} }";

pub(crate) type Job = Receiver<Result<(), String>>;

pub(crate) fn start(ctx: &eframe::egui::Context, path: &Path) -> Job {
    let (tx, rx) = mpsc::channel();
    let (ctx, path) = (ctx.clone(), path.to_path_buf());
    std::thread::spawn(move || {
        let _ = tx.send(send(&path));
        ctx.request_repaint();
    });
    rx
}

pub(crate) fn poll(job: &mut Option<Job>) -> Option<Result<(), String>> {
    let done = match job.as_ref()?.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("인쇄가 중간에 끝났습니다. 다시 눌러 주세요.".into()),
    };
    *job = None;
    Some(done)
}

#[cfg(test)]
fn send(path: &Path) -> Result<(), String> {
    if path.exists() { Ok(()) } else { Err("인쇄 파일이 없습니다.".into()) }
}

#[cfg(all(windows, not(test)))]
fn send(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let fail = || "인쇄를 보내지 못했습니다. 엑셀이 설치돼 있는지, 기본 프린터가 켜져 있는지 확인하세요.".to_string();
    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
        .env("TAXASS_PRINT", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|_| fail())?;
    // 숨은 Excel이 보이지 않는 창에서 멈추면 끝나지 않는다.
    for _ in 0..600 {
        match child.try_wait() {
            Ok(Some(status)) => return if status.success() { Ok(()) } else { Err(fail()) },
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(_) => return Err(fail()),
        }
    }
    let _ = child.kill();
    Err("인쇄가 2분이 지나도 끝나지 않았습니다. 프린터를 확인하고, 나온 종이가 없으면 다시 눌러 주세요.".into())
}

#[cfg(all(not(windows), not(test)))]
fn send(_: &Path) -> Result<(), String> {
    Err("인쇄는 윈도우에서만 됩니다.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    // PAPERLESS=결과.xlsx 로 실제 Excel에서 종이 없이 확인한다(PDF로 찍음).
    #[test]
    #[ignore = "needs Excel"]
    fn every_result_sheet_goes_to_the_printer() {
        let path = std::path::PathBuf::from(std::env::var_os("PAPERLESS").unwrap());
        let pdf = path.with_extension("pdf");
        let to =
            "$m=[Type]::Missing; [void]$b.PrintOut($m,$m,1,$false,'Microsoft Print to PDF',$true,$true,$env:OUTPDF)";
        let script = SCRIPT.replace("[void]$b.PrintOut()", to);
        assert_ne!(script, SCRIPT);
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .env("TAXASS_PRINT", &path)
            .env("OUTPDF", &pdf)
            .status()
            .unwrap();
        assert!(status.success() && pdf.exists());
    }
}
