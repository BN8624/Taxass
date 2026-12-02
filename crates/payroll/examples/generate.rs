//! 원본 `Payroll.exe --generate`와 같은 명령줄 도구(비교 시험용).
//! 사용법: cargo run -p payroll --example generate -- 원천.xlsx... 결과.xlsx

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(13..=16).contains(&args.len()) {
        eprintln!("--generate 원천 엑셀 12~15개 결과.xlsx");
        std::process::exit(2);
    }
    let (inputs, out) = args.split_at(args.len() - 1);
    let run = || -> Result<(), String> {
        let sources = inputs.iter().map(|p| payroll::Sheet::read(p.as_ref())).collect::<Result<Vec<_>, _>>()?;
        let ledger = payroll::Ledger::build(&sources)?;
        payroll::save(out[0].as_ref(), &ledger, &sources, false)
    };
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
