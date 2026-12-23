#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use ss_client::{app::run_app, logging::init_logging, paths::AppPaths};
use ss_client_platform::single_instance::SingleInstance;
use tracing::{error, info, warn};

fn main() {
    let paths = match AppPaths::discover() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("无法定位应用目录: {err}");
            return;
        }
    };

    let _log_guard = match init_logging(&paths.log_dir) {
        Ok(guard) => Some(guard),
        Err(err) => {
            eprintln!("初始化日志失败: {err}");
            None
        }
    };

    info!("SS Client 启动");

    let single_instance = match SingleInstance::acquire() {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => {
            info!("检测到已有实例，已通知其显示主窗口");
            return;
        }
        Err(err) => {
            warn!("单实例检查失败，继续启动: {err}");
            None
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("ss-client-runtime")
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("创建异步运行时失败: {err}");
            return;
        }
    };

    if let Err(err) = run_app(paths, runtime.handle().clone(), single_instance) {
        error!("应用运行失败: {err}");
        eprintln!("应用运行失败: {err}");
    }
}
