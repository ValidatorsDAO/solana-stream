//! The log, without credentials: RPC and HTTP errors print the URL of the request, and with it
//! any API key or webhook token.

use env_logger::{Builder, Env};
use solana_stream_sdk::redact::redact_urls;
use std::io::Write;

/// A logger that shows only the host of a URL. `RUST_LOG` overrides `default_level`.
pub fn builder(default_level: &str) -> Builder {
    let mut builder = Builder::from_env(Env::default().default_filter_or(default_level));
    builder.format(|out, record| {
        let (time, level) = (out.timestamp(), record.level());
        let style = out.default_level_style(level);
        let message = redact_urls(&record.args().to_string());
        writeln!(out, "[{time} {style}{level:<5}{style:#} {}] {message}", record.target())
    });
    builder
}

#[cfg(test)]
mod tests {
    use super::*;
    use env_logger::Target;
    use log::{Level, Log, Record};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_line_has_no_credentials_of_a_url() {
        let lines = Lines::default();
        let logger = builder("error")
            .target(Target::Pipe(Box::new(lines.clone())))
            .build();
        logger.log(
            &Record::builder()
                .level(Level::Error)
                .args(format_args!("request for https://edge.erpc.global/?api-key=SECRET failed"))
                .build(),
        );
        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("request for https://edge.erpc.global/… failed"), "{text}");
    }
}
