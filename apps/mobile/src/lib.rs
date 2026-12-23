extern crate gpui_mobile;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use atrix_client::{Remote, disk};
use atrix_ui::Profile;
use gpui_kit::App;

const REMOTE_FILE: &str = "remote.txt";

const NAME: &str = "Phone";

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

    RUNTIME.get_or_init(|| tokio::runtime::Runtime::new().expect("tokio runtime"))
}

fn data_dir() -> Option<PathBuf> {
    gpui_mobile::packages::path_provider::support_directory()
        .or_else(|_| gpui_mobile::packages::path_provider::documents_directory())
        .ok()
}

fn saved_remote(dir: Option<&PathBuf>) -> Option<Remote> {
    let link = std::fs::read_to_string(dir?.join(REMOTE_FILE)).ok()?;

    Remote::parse(&link)
}

fn save_remote(dir: &Path, remote: Option<&Remote>) -> std::io::Result<()> {
    let path = dir.join(REMOTE_FILE);
    match remote {
        Some(remote) => disk::persist(&path, remote.link().as_bytes()),
        None => std::fs::remove_file(path),
    }
}

fn identify(dir: Option<&PathBuf>) {
    let key = match dir.map(|dir| disk::secret(dir)) {
        Some(Ok(key)) => key,
        Some(Err(error)) => {
            log::error!("cannot keep the key of this phone: {error:#}");
            return;
        }
        None => return,
    };
    let name = phone_name().filter(|name| !name.trim().is_empty());

    atrix_client::identify(key, name.unwrap_or_else(|| NAME.to_owned()));
}

pub fn start(cx: &mut App) {
    let dir = data_dir();
    identify(dir.as_ref());
    let remote = saved_remote(dir.as_ref());
    let save_dir = dir.clone();

    atrix_ui::init(
        cx,
        runtime().handle().clone(),
        Profile {
            me: "mobile".to_owned(),
            pairing: None,
            data_dir: dir,
            save_remote: Some(Arc::new(move |remote| {
                if let Some(dir) = &save_dir
                    && let Err(error) = save_remote(dir, remote)
                {
                    log::warn!("cannot save the pairing link: {error}");
                }
            })),
        },
    );

    #[cfg(target_os = "android")]
    cx.set_global(atrix_ui::Scanner(scan_qr));

    #[cfg(target_os = "android")]
    let _ = atrix_ui::update::INSTALLER.set(atrix_ui::update::Installer {
        folder: update_folder,
        install: install_update,
    });

    #[cfg(target_os = "ios")]
    cx.set_global(atrix_ui::SafeArea(ios_safe_area));

    if let Err(error) = atrix_ui::open(cx, remote, None, true) {
        log::error!("cannot open the window: {error:#}");
    }
    cx.activate(true);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui_kit::Application;
    use gpui_mobile::android::jni;

    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Warn)
            .with_tag("atrix"),
    );
    jni::install_panic_hook();

    let _platform = jni::init_platform(&app);
    let Some(shared) = jni::shared_platform() else {
        log::error!("no android platform");
        return;
    };

    Application::with_platform(shared.into_rc())
        .with_assets(atrix_ui::Assets)
        .run(start);

    std::process::exit(0);
}

#[cfg(target_os = "android")]
fn phone_name() -> Option<String> {
    use gpui_mobile::android::jni as helpers;
    use jni::objects::JValue;

    let named = helpers::with_env(|env| {
        let activity = helpers::activity(env)?;
        let key = env
            .new_string("device_name")
            .map_err(|error| error.to_string())?;
        let resolver = env
            .call_method(
                &activity,
                jni::jni_str!("getContentResolver"),
                jni::jni_sig!("()Landroid/content/ContentResolver;"),
                &[],
            )
            .and_then(|value| value.l())
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;
        let name = env
            .call_static_method(
                jni::jni_str!("android/provider/Settings$Global"),
                jni::jni_str!("getString"),
                jni::jni_sig!(
                    "(Landroid/content/ContentResolver;Ljava/lang/String;)Ljava/lang/String;"
                ),
                &[JValue::Object(&resolver), JValue::Object(&key)],
            )
            .and_then(|value| value.l())
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;

        Ok((!name.is_null()).then(|| helpers::get_string(env, &name)))
    });

    named.unwrap_or_else(|error| {
        log::warn!("cannot read the name of this phone: {error}");
        None
    })
}

#[cfg(not(target_os = "android"))]
fn phone_name() -> Option<String> {
    None
}

#[cfg(target_os = "ios")]
fn ios_safe_area() -> gpui_kit::Edges<gpui_kit::Pixels> {
    let (top, bottom, left, right) = gpui_mobile::safe_area_insets();

    gpui_kit::Edges {
        top: gpui_kit::px(top),
        right: gpui_kit::px(right),
        bottom: gpui_kit::px(bottom),
        left: gpui_kit::px(left),
    }
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_register_app() {
    gpui_mobile::ios::ffi::set_app_callback(Box::new(start));
}

#[cfg(target_os = "ios")]
pub fn ios_main() {
    gpui_ios_register_app();
    gpui_mobile::ios::ffi::run_app();
}

#[cfg(target_os = "android")]
fn scan_qr() -> Result<Option<String>, String> {
    use gpui_mobile::android::jni as helpers;
    use jni::objects::JValue;

    helpers::with_env(|env| {
        let activity = helpers::activity(env)?;
        let class = helpers::find_app_class(env, "dev.atrix.app.AtrixScanner")?;
        let value = env
            .call_static_method(
                &class,
                jni::jni_str!("scan"),
                jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                &[JValue::Object(&activity)],
            )
            .and_then(|value| value.l())
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;

        Ok((!value.is_null()).then(|| helpers::get_string(env, &value)))
    })
}

#[cfg(target_os = "android")]
fn update_folder() -> Result<std::path::PathBuf, String> {
    use gpui_mobile::android::jni as helpers;
    use jni::objects::JValue;

    helpers::with_env(|env| {
        let activity = helpers::activity(env)?;
        let class = helpers::find_app_class(env, "dev.atrix.app.AtrixInstaller")?;
        let value = env
            .call_static_method(
                &class,
                jni::jni_str!("folder"),
                jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                &[JValue::Object(&activity)],
            )
            .and_then(|value| value.l())
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;

        Ok(helpers::get_string(env, &value).into())
    })
}

#[cfg(target_os = "android")]
fn install_update(path: &std::path::Path) -> Result<(), String> {
    use gpui_mobile::android::jni as helpers;
    use jni::objects::JValue;

    helpers::with_env(|env| {
        let activity = helpers::activity(env)?;
        let class = helpers::find_app_class(env, "dev.atrix.app.AtrixInstaller")?;
        let path = env
            .new_string(path.to_string_lossy())
            .map_err(|error| error.to_string())?;
        env.call_static_method(
            &class,
            jni::jni_str!("install"),
            jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)V"),
            &[JValue::Object(&activity), JValue::Object(&path)],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;

        Ok(())
    })
}
