#![cfg(target_os = "android")]

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::thread;

use jni::{
    objects::{JObject, JString},
    sys::jint,
    JNIEnv,
};
use stream4fun_core::db::Database;
use stream4fun_server::{
    build_router, ensure_default_catalog, Access, AppState, UpdateChecker, DEFAULT_CINEMETA_URL,
};

#[no_mangle]
pub extern "system" fn Java_app_stream4fun_tv_LocalEngine_startNative(
    mut env: JNIEnv,
    _receiver: JObject,
    directory: JString,
    password: JString,
) -> jint {
    let result = (|| -> anyhow::Result<u16> {
        let directory: String = env.get_string(&directory)?.into();
        let password: String = env.get_string(&password)?.into();
        start(PathBuf::from(directory), password)
    })();
    match result {
        Ok(port) => jint::from(port),
        Err(_) => {
            let _ = env.throw_new(
                "java/lang/IllegalStateException",
                "Não foi possível iniciar o Stream4Fun na TV.",
            );
            0
        }
    }
}

fn start(directory: PathBuf, password: String) -> anyhow::Result<u16> {
    let (ready, startup) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("stream4fun-tv".into())
        .spawn(move || {
            let result = (|| -> anyhow::Result<()> {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()?;
                runtime.block_on(async {
                    let db = Database::open(&directory.join("stream4fun.db"))?;
                    let mut state = AppState::new(db, directory.join("downloads"))?;
                    // Android loopback is shared with other apps on the device.
                    state.access = Arc::new(Access::new(Some(password), Vec::new()));
                    state.updates =
                        Arc::new(UpdateChecker::with_url(state.media_http.clone(), None));
                    let listener =
                        tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
                    let port = listener.local_addr()?.port();
                    let catalog_state = state.clone();
                    tokio::spawn(async move {
                        ensure_default_catalog(&catalog_state, DEFAULT_CINEMETA_URL).await;
                        catalog_state.warm_manifests();
                    });
                    if ready.send(Ok(port)).is_ok() {
                        axum::serve(listener, build_router(state)).await?;
                    }
                    Ok(())
                })
            })();
            if let Err(error) = result {
                let _ = ready.try_send(Err(error));
            }
        })?;
    startup.recv()?
}
