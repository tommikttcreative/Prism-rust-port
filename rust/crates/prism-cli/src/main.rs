use prism_core::RefusalRun;
use std::io::{self, BufRead, Write};

fn main() {
    if let Err(error) = run(io::stdin().lock(), io::stdout().lock()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run(input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut run = RefusalRun::new();
    writeln!(
        output,
        "Prism Rust engine diagnostic (type help for commands)"
    )?;

    for line in input.lines() {
        let line = line?;
        match line.trim() {
            "refused" => {
                let stopped = run.refused();
                writeln!(
                    output,
                    "in_a_row={} holds_autoplay={} stopped={stopped}",
                    run.in_a_row(),
                    run.holds_autoplay()
                )?;
            }
            "heard" => {
                let autoplay_was_held = run.over();
                writeln!(
                    output,
                    "in_a_row={} holds_autoplay={} autoplay_was_held={autoplay_was_held}",
                    run.in_a_row(),
                    run.holds_autoplay()
                )?;
            }
            "status" => writeln!(
                output,
                "in_a_row={} holds_autoplay={}",
                run.in_a_row(),
                run.holds_autoplay()
            )?,
            "help" => writeln!(output, "Commands: refused, heard, status, help, quit")?,
            "quit" => break,
            "" => {}
            command => {
                writeln!(
                    output,
                    "Unknown command: {command}. Type help for commands."
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_reports_autoplay_hold_and_reset() {
        let commands = "refused\nrefused\nrefused\nstatus\nheard\nstatus\nquit\n";
        let mut output = Vec::new();
        run(commands.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();

        assert!(output.contains("in_a_row=3 holds_autoplay=true"));
        assert!(output.contains("in_a_row=0 holds_autoplay=false autoplay_was_held=true"));
    }
}
