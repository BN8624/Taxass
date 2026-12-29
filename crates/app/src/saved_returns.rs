//! 위하고에 저장된 신고서를 조회해 오는 한 번의 요청. 급여와 부가세의 신고서 대조 창이 함께 쓴다. [PAY-D25] [VAT-D06]
use crate::payroll_link::{Event, Link, Returns, Wehago};
use crate::receiving::Wait;

#[derive(Default)]
pub struct Lookup {
    wait: Option<Wait>,
    pub status: String,
    log: Vec<(String, bool)>,
    got: Option<Returns>,
}

impl Lookup {
    pub fn is_busy(&self) -> bool {
        self.wait.is_some()
    }

    pub fn start(&mut self, w: &Wehago, probe: impl Fn(&Link) -> Result<(), String>) -> Result<(), String> {
        self.stop(&w.link);
        w.extension.as_ref().map_err(|e| format!("확장 프로그램 파일을 풀지 못했습니다: {e}"))?;
        probe(&w.link)?;
        *self = Self { wait: Some(Wait::page()), status: "위하고의 업체 확인 중".into(), ..Self::default() };
        Ok(())
    }

    pub fn stop(&mut self, link: &Link) {
        if self.wait.take().is_some() {
            link.stop();
        }
    }

    /// run은 확인한 위하고 업체(상호, 업체코드, 연도, 탭)가 맞는지 보고 조회를 시킨다. 끝났을 때만 Some이다.
    pub fn poll(
        &mut self,
        link: &Link,
        mut run: impl FnMut(&str, &str, i32, i64) -> Result<(), String>,
    ) -> Option<Result<Returns, String>> {
        for event in self.wait.as_mut()?.poll(link, &mut self.status, &mut self.log) {
            let end = match event {
                Event::Site { company, company_code, year, tab_id } => match run(&company, &company_code, year, tab_id)
                {
                    Ok(()) => {
                        self.wait = Some(Wait::page());
                        self.status = "신고서 조회 중".into();
                        continue;
                    }
                    Err(e) => Err(e),
                },
                Event::Returns(r) => {
                    self.got = Some(r);
                    continue;
                }
                Event::Done { .. } => self.got.take().ok_or_else(|| "신고서를 가져오지 못했습니다.".into()),
                Event::Failed(e) => Err(e),
                _ => continue,
            };
            self.wait = None;
            return Some(end);
        }
        None
    }
}
