//! The new-board wizard's set-up commands (`station::provision_ops`): board tools, the camera's
//! plugins and a capture, BASIR's code built on the board, the switch, the clean-up, the final check.
//! Every name starts with `prov_`, so it never meets another page's command.

use std::path::PathBuf;

use station_core::board_tools::ToolFile;
use station_core::gitsrc::RepoInfo;
use station_core::provision::NotOwned;
use station_core::provisioner::{BuildPlan, CameraPlan, CameraSoftware, Capture, CleanupOutcome, CleanupPlan, SwitchPlan};
use station_core::station::{FinalCheck, PathsView};
use tauri::{AppHandle, Manager, State};

use crate::{AppState, Res};

/// The board tools that came with the installer.
fn bundled(app: &AppHandle) -> Option<PathBuf> {
    app.path().resource_dir().ok().map(|d| d.join("board-tools"))
}

#[tauri::command]
pub async fn prov_board_tools(app: AppHandle, s: State<'_, AppState>) -> Res<Vec<ToolFile>> {
    Ok(s.station.board_tools(bundled(&app)).await)
}

#[tauri::command]
pub async fn prov_board_tools_import(s: State<'_, AppState>, path: String) -> Res<ToolFile> {
    s.station.board_tools_import(path).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_board_tools_download(s: State<'_, AppState>, names: Vec<String>) -> Res<Vec<ToolFile>> {
    s.station.board_tools_download(names).await.map_err(Into::into)
}

#[tauri::command]
pub fn prov_board_tools_release(l4t: Option<String>) -> Vec<String> {
    station_core::board_tools::release_names(l4t.as_deref())
}

#[tauri::command]
pub async fn prov_camera_software(app: AppHandle, s: State<'_, AppState>, board_key: String) -> Res<CameraSoftware> {
    s.station.camera_software(&board_key, bundled(&app)).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_camera_plan(app: AppHandle, s: State<'_, AppState>, board_key: String) -> Res<CameraPlan> {
    s.station.camera_software_plan(&board_key, bundled(&app)).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_camera_start(s: State<'_, AppState>, board_key: String, plan_id: String, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.camera_software_start(&board_key, &plan_id, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_capture(s: State<'_, AppState>, board_key: String, sudo_password: Option<String>, use_login_password: bool) -> Res<Capture> {
    s.station.camera_capture_test(&board_key, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_code_info(s: State<'_, AppState>, repo: Option<String>) -> Res<RepoInfo> {
    Ok(s.station.code_info(repo).await)
}

#[tauri::command]
pub async fn prov_build_plan(app: AppHandle, s: State<'_, AppState>, board_key: String, repo: Option<String>, rev: Option<String>, switch_after: bool) -> Res<BuildPlan> {
    s.station.build_plan(&board_key, repo, rev, switch_after, bundled(&app)).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_build_start(s: State<'_, AppState>, board_key: String, plan_id: String, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.build_start(&board_key, &plan_id, sudo_password, use_login_password).await.map_err(Into::into)
}

#[derive(serde::Serialize)]
pub struct CmakeOnBoard {
    path: String,
    version: String,
}

#[tauri::command]
pub async fn prov_cmake_install(app: AppHandle, s: State<'_, AppState>, board_key: String) -> Res<CmakeOnBoard> {
    let (path, version) = s.station.cmake_install(&board_key, bundled(&app)).await?;
    Ok(CmakeOnBoard { path, version })
}

#[tauri::command]
pub async fn prov_switch_plan(s: State<'_, AppState>, board_key: String, to_build: String) -> Res<SwitchPlan> {
    s.station.switch_plan(&board_key, &to_build).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_switch_start(s: State<'_, AppState>, board_key: String, plan_id: String, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.switch_start(&board_key, &plan_id, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_restart(s: State<'_, AppState>, board_key: String, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.services_restart(&board_key, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_cleanup_plan(s: State<'_, AppState>, board_key: String) -> Res<CleanupPlan> {
    s.station.cleanup_plan(&board_key).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_cleanup_run(s: State<'_, AppState>, board_key: String, plan_id: String, only: Option<Vec<String>>, sudo_password: Option<String>, use_login_password: bool) -> Res<CleanupOutcome> {
    s.station.cleanup_run(&board_key, &plan_id, only, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_owners(s: State<'_, AppState>, board_key: String) -> Res<Vec<NotOwned>> {
    s.station.owners_check(&board_key).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_owners_fix(s: State<'_, AppState>, board_key: String, paths: Vec<String>, sudo_password: Option<String>, use_login_password: bool) -> Res<Vec<NotOwned>> {
    s.station.owners_fix(&board_key, paths, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_config_paths(s: State<'_, AppState>, board_key: String) -> Res<PathsView> {
    s.station.config_paths(&board_key).await.map_err(Into::into)
}

#[tauri::command]
pub async fn prov_final_check(s: State<'_, AppState>, board_key: String, expect: Option<String>) -> Res<FinalCheck> {
    s.station.final_check(&board_key, expect).await.map_err(Into::into)
}
