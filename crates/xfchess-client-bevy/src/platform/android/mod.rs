#![cfg(target_os = "android")]
#![allow(unsafe_code)]

use super::{PlatformCapabilities, PlatformPaths, WalletIntegration};
use bevy::android::android_activity::AndroidApp;
use jni::JavaVM;
use jni::{objects::JObject, refs::Global};
use std::path::PathBuf;

fn android_app() -> Result<&'static AndroidApp, String> {
    bevy::android::ANDROID_APP
        .get()
        .ok_or_else(|| "ANDROID_APP not set: call from within Bevy's android_main".to_string())
}

fn java_vm(app: &AndroidApp) -> JavaVM {
    // SAFETY: android-activity hands out the process's JavaVM, which outlives the app.
    unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }
}

pub(super) fn detect_paths() -> PlatformPaths {
    let app = bevy::android::ANDROID_APP.get();
    let private = app.and_then(AndroidApp::internal_data_path);
    let external = app.and_then(AndroidApp::external_data_path);
    let native_libraries = native_library_dir().ok();
    PlatformPaths {
        config: private.clone(),
        app_config: private.clone(),
        local_data: private.clone(),
        data: private.clone(),
        documents: external,
        global_session_data: private,
        native_libraries,
    }
}

pub(super) fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        wallet_integration: WalletIntegration::NativeWallet,
        file_dialogs: false,
        self_update: false,
    }
}

pub fn init_tls_verifier() -> Result<(), String> {
    let app = android_app()?;
    let vm = java_vm(app);
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;

    vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: Android owns this global reference; `app` keeps it valid throughout
        // the attached callback. Borrow it without taking ownership of Android's ref.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_raw)? };
        let context = env.new_local_ref(&activity)?;
        rustls_platform_verifier::android::init_with_env(env, context)
    })
    .map_err(|e| format!("rustls_platform_verifier::android::init_with_env failed: {e}"))
}

/// Call `MainActivity.walletRequest(op, provider, payload)` and return its raw reply.
/// Blocks this thread while the wallet is on screen, so never call it from the game loop.
pub fn wallet_request(op: i32, provider: i32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let app = android_app()?;
    let vm = java_vm(app);
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;

    vm.attach_current_thread(|env| -> Result<Vec<u8>, jni::errors::Error> {
        // SAFETY: `app` outlives this callback and owns the borrowed global reference.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_raw)? };
        let payload = env.byte_array_from_slice(payload)?;
        let reply = env.call_method(
            &activity,
            jni::jni_str!("walletRequest"),
            jni::jni_sig!("(II[B)[B"),
            &[
                jni::JValue::Int(op),
                jni::JValue::Int(provider),
                jni::JValue::from(&payload),
            ],
        );
        let reply = match reply {
            Ok(value) => value.l()?,
            Err(error) => {
                // walletRequest catches everything; this only guards against a bug there
                // leaving an exception pending on a thread the JVM will reuse.
                if env.exception_check() {
                    env.exception_describe();
                    env.exception_clear();
                }
                return Err(error);
            }
        };
        let reply = jni::objects::JByteArray::cast_local(env, reply)?;
        env.convert_byte_array(&reply)
    })
    .map_err(|e| format!("Wallet request failed: {e}"))
}

/// Pixels at the left, top, right and bottom screen edges hidden by a camera cutout, from
/// `MainActivity.cutoutInset(edge)`.
pub fn cutout_insets() -> Result<[i32; 4], String> {
    let app = android_app()?;
    let vm = java_vm(app);
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;

    vm.attach_current_thread(|env| -> Result<[i32; 4], jni::errors::Error> {
        // SAFETY: `app` outlives this callback and owns the borrowed global reference.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_raw)? };
        let mut insets = [0; 4];
        for (edge, inset) in (0..).zip(&mut insets) {
            let value = env.call_method(
                &activity,
                jni::jni_str!("cutoutInset"),
                jni::jni_sig!("(I)I"),
                &[jni::JValue::Int(edge)],
            );
            *inset = match value {
                Ok(value) => value.i()?,
                Err(error) => {
                    // Never leave an exception pending on the game's thread.
                    if env.exception_check() {
                        env.exception_clear();
                    }
                    return Err(error);
                }
            };
        }
        Ok(insets)
    })
    .map_err(|e| format!("cutoutInset failed: {e}"))
}

/// The package that installed this app (`PackageManager.getInstallSourceInfo`, API 30+),
/// e.g. the dApp Store's, or `None` for `adb install` and on any lookup failure.
pub fn installer_package() -> Option<String> {
    let app = android_app().ok()?;
    let vm = java_vm(app);
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;

    let result = vm.attach_current_thread(|env| -> Result<Option<String>, jni::errors::Error> {
        // SAFETY: `app` outlives this callback and owns the borrowed global reference.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_raw)? };
        let lookup = (|| -> Result<Option<String>, jni::errors::Error> {
            let package_name = env
                .call_method(
                    &activity,
                    jni::jni_str!("getPackageName"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let manager = env
                .call_method(
                    &activity,
                    jni::jni_str!("getPackageManager"),
                    jni::jni_sig!("()Landroid/content/pm/PackageManager;"),
                    &[],
                )?
                .l()?;
            let source = env
                .call_method(
                    &manager,
                    jni::jni_str!("getInstallSourceInfo"),
                    jni::jni_sig!("(Ljava/lang/String;)Landroid/content/pm/InstallSourceInfo;"),
                    &[jni::JValue::from(&package_name)],
                )?
                .l()?;
            let installer = env
                .call_method(
                    &source,
                    jni::jni_str!("getInstallingPackageName"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if installer.is_null() {
                return Ok(None);
            }
            let installer = jni::objects::JString::cast_local(env, installer)?;
            installer.try_to_string(env).map(Some)
        })();
        if lookup.is_err() && env.exception_check() {
            // NameNotFoundException and friends: treat as "unknown installer".
            env.exception_clear();
        }
        lookup
    });
    result.ok().flatten()
}

pub fn native_library_dir() -> Result<PathBuf, String> {
    let app = android_app()?;
    let vm = java_vm(app);
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;

    vm.attach_current_thread(|env| -> Result<PathBuf, jni::errors::Error> {
        // SAFETY: `app` outlives this callback and owns the borrowed global reference.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_raw)? };
        let application = env
            .call_method(
                &activity,
                jni::jni_str!("getApplicationInfo"),
                jni::jni_sig!("()Landroid/content/pm/ApplicationInfo;"),
                &[],
            )?
            .l()?;
        let native_dir = env
            .get_field(
                &application,
                jni::jni_str!("nativeLibraryDir"),
                jni::jni_sig!("Ljava/lang/String;"),
            )?
            .l()?;
        let native_dir = jni::objects::JString::cast_local(env, native_dir)?;
        let native_dir = native_dir.try_to_string(env)?;
        Ok(PathBuf::from(native_dir))
    })
    .map_err(|e| format!("nativeLibraryDir lookup failed: {e}"))
}

pub fn handle_app_lifecycle(
    mut lifecycle_events: bevy::ecs::message::MessageReader<bevy::window::AppLifecycle>,
    sinks: bevy::prelude::Query<&bevy::audio::AudioSink>,
) {
    use bevy::audio::AudioSinkPlayback;

    for event in lifecycle_events.read() {
        match event {
            bevy::window::AppLifecycle::Suspended => {
                for sink in &sinks {
                    sink.pause();
                }
            }
            bevy::window::AppLifecycle::Running => {
                for sink in &sinks {
                    sink.play();
                }
            }
            _ => {}
        }
    }
}
