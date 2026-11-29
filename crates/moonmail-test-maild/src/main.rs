use {
    moonmail_test_maild::{Config, Error, Result, Server},
    std::{path::PathBuf, time::Duration},
};

fn next_usize(args: &mut impl Iterator<Item = String>, flag: &'static str) -> Result<usize> {
    args.next()
        .ok_or(Error::Invalid(flag))?
        .parse()
        .map_err(|_| Error::Invalid(flag))
}

fn run() -> Result {
    let mut config = Config {
        ports: [1993, 1465, 1143, 1587],
        ..Default::default()
    };
    let mut state = PathBuf::from("target/test-maild");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                config.bind = args
                    .next()
                    .ok_or(Error::Invalid("Missing bind address"))?
                    .parse()
                    .map_err(|_| Error::Invalid("Invalid bind address"))?
            },
            "--state" => {
                state = args
                    .next()
                    .ok_or(Error::Invalid("Missing state directory"))?
                    .into()
            },
            "--ephemeral-ports" => config.ports = [0; 4],
            "--server-sent" => config.server_sent = true,
            "--no-header-search" => config.header_search_misses = true,
            "--no-idle" => config.disable_idle = true,
            "--max-messages" => {
                config.max_messages = next_usize(&mut args, "Invalid --max-messages value")?;
            },
            "--max-bytes" => {
                config.max_bytes = next_usize(&mut args, "Invalid --max-bytes value")?;
            },
            "--max-message-bytes" => {
                config.max_message_bytes =
                    next_usize(&mut args, "Invalid --max-message-bytes value")?;
            },
            "--io-timeout" => {
                let secs = next_usize(&mut args, "Invalid --io-timeout value")?;
                config.io_timeout = Duration::from_secs(secs.max(1) as u64);
            },
            "--seed-corpus" => {
                config.seed_corpus = next_usize(&mut args, "Invalid --seed-corpus value")?;
            },
            "--help" => {
                println!(
                    "moonmail-test-maild [--bind IP] [--state DIR] [--ephemeral-ports] [--server-sent] [--no-header-search] [--no-idle] [--max-messages N] [--max-bytes N] [--max-message-bytes N] [--io-timeout SECS] [--seed-corpus N]\nEphemeral fixture accounts: alice@moonmail.test / bob@moonmail.test\nPassword: moonmail-test-only\nDefault ports: IMAPS 1993, SMTPS 1465, IMAP STARTTLS 1143, SMTP STARTTLS 1587\n--no-header-search makes SEARCH HEADER match nothing, like Stalwart 0.15.5.\n--no-idle omits IDLE from CAPABILITY and rejects IDLE commands.\n--seed-corpus N seeds N deterministic synthetic messages into alice's INBOX and writes corpus.json.\nWrites ca.der, ca.pem and ready.json; mail and TLS keys remain in memory."
                );
                return Ok(());
            },
            _ => return Err(Error::Invalid("Unknown argument; use --help")),
        }
    }
    std::fs::create_dir_all(&state)?;
    // Remove stale readiness before binding; a failed startup must not look ready.
    match std::fs::remove_file(state.join("ready.json")) {
        Ok(()) => {},
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
        Err(e) => return Err(e.into()),
    }
    let server = Server::start(config)?;
    std::fs::write(state.join("ca.der"), &server.ca_der)?;
    std::fs::write(state.join("ca.pem"), &server.ca_pem)?;
    if !server.corpus_manifest.is_empty() {
        std::fs::write(
            state.join("corpus.json.tmp"),
            serde_json::to_vec_pretty(&server.corpus_manifest)?,
        )?;
        std::fs::rename(state.join("corpus.json.tmp"), state.join("corpus.json"))?;
    }
    std::fs::write(
        state.join("ready.json.tmp"),
        serde_json::to_vec(&server.endpoints)?,
    )?;
    std::fs::rename(state.join("ready.json.tmp"), state.join("ready.json"))?;
    println!(
        "Test mail daemon ready: {}",
        serde_json::to_string(&server.endpoints)?
    );
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        },
    }
}
