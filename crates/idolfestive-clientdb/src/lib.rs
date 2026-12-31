pub mod apk_patcher;
pub mod asset_index;
pub mod dex_telemetry;
pub mod local_cdn;
pub mod manifest;
pub mod rekey;
pub mod stock_delta;

pub use apk_patcher::{
    ARM64_IDOLFESTIVE_SO_ENTRY, ARM64_MAIN_ORIG_SO_ENTRY, ARM64_MAIN_SO_ENTRY,
    ARM64_UNPACK_SO_ENTRY, ApkActionPlanItem, ApkBaseKind, ApkInspectionReport, ApkPatchReport,
    ApkPatchRequest, ApkStructureReport, BILLING_OVERLAY_DEX_REL_PATH, BRIDGE_CONFIG_ASSET,
    DEFAULT_BRIDGE_LISTEN_URL, HostSigningTools, NativeLibAlignmentInfo, ZipAlignmentReport,
    build_bridge_config_json, detect_billing_overlay_dex, detect_rust_bridge_artifacts,
    detect_rust_main_shim, discover_workspace_apks, inspect_apk, inspect_apk_with_workspace,
    patch_apk, patch_apk_unsigned_aligned, patch_il2cpp_metadata, verify_apk_zip_alignment,
};
pub use stock_delta::{
    DeltaHunk, STOCK_PATCHES_REL_DIR, StockDeltaManifest, StockFileDelta, apply_file_delta,
    diff_equal_size_files, load_stock_delta_manifests, sha256_hex,
};
pub use asset_index::{AssetIndex, DownloadData, MetapackInfo, PackInfo};
pub use dex_telemetry::{
    ApkSecurityAudit, DexTelemetryPatchSummary, KLAB_UNITY_BRIDGE_DESCRIPTOR,
    KLAB_UNITY_BRIDGE_RENAMED_DESCRIPTOR, PRIVATE_EXCHANGE_DIALOG_DESCRIPTOR,
    TelemetryEndpointFinding, audit_apk_telemetry, dex_has_private_billing_overlay,
    patch_dex_telemetry, rename_dex_unity_bridge_class,
};
pub use local_cdn::{
    LocalAssetLocation, LocalCdnStore, OfflineCheckItem, OfflineReadinessReport, TarArchiveSummary,
};
pub use manifest::{FileReference, Manifest};
pub use rekey::{RegionSyncReport, sync_all_regions, sync_all_regions_for, sync_region, sync_region_langs};
