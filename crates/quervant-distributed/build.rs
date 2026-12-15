//! Build script: generates the internal node-control protobuf bindings.
//!
//! `protoc-bin-vendored` supplies a pinned host `protoc` through Cargo, so no
//! system-protoc installation or process environment mutation is required.

#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/internal/v1/control.proto");
    println!("cargo:rerun-if-changed=proto/internal/v1/authority.proto");
    println!("cargo:rerun-if-changed=proto/internal/v1/lifecycle.proto");

    let mut config = tonic_prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);

    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_with_config(
            config,
            &[
                "proto/internal/v1/control.proto",
                "proto/internal/v1/authority.proto",
                "proto/internal/v1/lifecycle.proto",
            ],
            &["proto"],
        )?;

    Ok(())
}
