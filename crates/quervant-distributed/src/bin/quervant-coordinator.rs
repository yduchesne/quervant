use std::path::PathBuf;

use quervant_distributed::host::{
    HostError, process_runtime_threads, run_coordinator, validate_process_environment,
    wait_for_shutdown_signal,
};

fn main() {
    if let Err(error) = validate_process_environment() {
        eprintln!("{}", error.code());
        std::process::exit(97);
    }
    let mut args = std::env::args_os();
    let _program = args.next();
    let Some(config) = args.next() else {
        eprintln!("{}", HostError::InvalidArguments.code());
        std::process::exit(2);
    };
    if args.next().is_some() {
        eprintln!("{}", HostError::InvalidArguments.code());
        std::process::exit(2);
    }
    let config = PathBuf::from(config);
    if !config.is_absolute() {
        eprintln!("{}", HostError::InvalidArguments.code());
        std::process::exit(2);
    }
    const HOST_STACK_BYTES: usize = 32 * 1024 * 1024;
    let worker = match std::thread::Builder::new()
        .name("quervant-host-main".to_owned())
        .stack_size(HOST_STACK_BYTES)
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(process_runtime_threads())
                .thread_stack_size(HOST_STACK_BYTES)
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => {
                    eprintln!("{}", HostError::TaskFailed.code());
                    return 1;
                }
            };
            let status = runtime.block_on(async move {
                let shutdown = tokio_util::sync::CancellationToken::new();
                let signal_shutdown = shutdown.clone();
                tokio::spawn(async move {
                    wait_for_shutdown_signal(signal_shutdown).await;
                });
                run_coordinator(&config, shutdown).await
            });
            match status {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("{}", error.code());
                    // Terminate the process immediately so an owned quarantine
                    // task retaining the root lock (and any blocked owned task)
                    // is released only by OS process termination after threads
                    // cease, never by dropping the Tokio runtime early.
                    std::process::exit(1);
                }
            }
        }) {
        Ok(worker) => worker,
        Err(_) => {
            eprintln!("{}", HostError::TaskFailed.code());
            std::process::exit(1);
        }
    };
    match worker.join() {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(_) => {
            eprintln!("{}", HostError::TaskFailed.code());
            std::process::exit(1);
        }
    }
}
