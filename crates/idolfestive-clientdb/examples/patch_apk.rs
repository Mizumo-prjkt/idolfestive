use anyhow::{Context, Result};
use idolfestive_clientdb::{
    ApkPatchRequest, build_bridge_config_json, detect_billing_overlay_dex,
    detect_rust_bridge_artifacts, detect_rust_main_shim, patch_apk,
};
use std::env;
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 4 {
        eprintln!(
            "Usage: {} <source.apk> <output.apk> <server_urls> [publickey.pem]",
            args.first().map(String::as_str).unwrap_or("patch_apk")
        );
        std::process::exit(2);
    }

    let ws = env::current_dir().context("resolve current directory")?;
    let source_apk = PathBuf::from(&args[1]);
    let output_apk = PathBuf::from(&args[2]);
    let server_urls = args[3].clone();
    let pem_path = args.get(4).map(PathBuf::from).or_else(|| {
        let root_pem = ws.join("publickey.pem");
        root_pem.is_file().then_some(root_pem)
    });

    let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&ws);
    let main_shim_so = detect_rust_main_shim(&ws);
    let billing_overlay_dex = detect_billing_overlay_dex(&ws);

    let req = ApkPatchRequest {
        source_apk,
        output_apk,
        workspace_root: ws,
        new_server_url: server_urls.clone(),
        server_public_key_pem: pem_path,
        replace_rsa_key: true,
        strip_embedded_server_zip: true,
        strip_stock_incompatible_libs: true,
        apply_stock_delta: true,
        redirect_telemetry_to_server: true,
        inject_rust_bridge: true,
        bridge_lib_so: bridge_so,
        unpack_lib_so: unpack_so,
        main_shim_so,
        bridge_config_json: Some(build_bridge_config_json(&server_urls)),
        inject_billing_overlay: billing_overlay_dex.is_some(),
        billing_overlay_dex,
    };

    let report = patch_apk(&req)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
