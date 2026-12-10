use aximar_core::maxima::backend::{Backend, BackendKind, ContainerEngine};
use aximar_core::session_ops::{Preload, SessionSettings};

/// Build a Backend from environment variables.
pub fn backend_from_env() -> Backend {
    let kind = match std::env::var("AXIMAR_BACKEND").as_deref() {
        Ok("docker") => BackendKind::Docker,
        Ok("wsl") => BackendKind::Wsl,
        _ => BackendKind::Local,
    };

    let docker_image = std::env::var("AXIMAR_DOCKER_IMAGE").unwrap_or_default();
    let wsl_distro = std::env::var("AXIMAR_WSL_DISTRO").unwrap_or_default();

    let container_engine = match std::env::var("AXIMAR_CONTAINER_ENGINE").as_deref() {
        Ok("podman") => ContainerEngine::Podman,
        _ => ContainerEngine::Docker,
    };

    Backend::from_config(kind, &docker_image, &wsl_distro, container_engine)
}

pub fn maxima_path_from_env() -> Option<String> {
    std::env::var("AXIMAR_MAXIMA_PATH")
        .ok()
        .filter(|p| !p.is_empty())
}

pub fn eval_timeout_from_env() -> u64 {
    std::env::var("AXIMAR_EVAL_TIMEOUT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30)
}

/// What each new session preloads: `option` (from `--preload`) when given,
/// else `env` (from `AXIMAR_PRELOAD`), else ax-plots.  Either takes `none`
/// or a comma-separated list of package names.
pub fn resolve_preload(option: Option<&str>, env: Option<&str>) -> Result<Vec<Preload>, String> {
    match option.or(env.filter(|v| !v.trim().is_empty())) {
        Some(list) => Preload::parse_list(list),
        None => Ok(Preload::defaults()),
    }
}

/// Session settings from the environment, read once at startup.
/// `preload` is the `--preload` option, which wins over `AXIMAR_PRELOAD`.
pub fn session_settings_from_env(preload: Option<&str>) -> Result<SessionSettings, String> {
    let env = std::env::var("AXIMAR_PRELOAD").ok();
    Ok(SessionSettings {
        backend: backend_from_env(),
        maxima_path: maxima_path_from_env(),
        eval_timeout: eval_timeout_from_env(),
        preload: resolve_preload(preload, env.as_deref())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preload_parses_none() {
        assert_eq!(resolve_preload(Some("none"), None), Ok(vec![]));
        assert_eq!(resolve_preload(None, Some("none")), Ok(vec![]));
    }

    #[test]
    fn preload_parses_a_list() {
        assert_eq!(
            resolve_preload(Some("ax-plots, distrib,numerics-optimize"), None),
            Ok(vec![
                Preload::AxPlots,
                Preload::Package("distrib".into()),
                Preload::Package("numerics-optimize".into()),
            ])
        );
        assert!(resolve_preload(Some("distrib,"), None).is_err());
        assert!(resolve_preload(Some("dis\"trib"), None).is_err());
        assert!(resolve_preload(Some("two words"), None).is_err());
    }

    #[test]
    fn option_overrides_environment() {
        assert_eq!(
            resolve_preload(Some("ax-plots"), Some("none")),
            Ok(vec![Preload::AxPlots])
        );
        assert_eq!(
            resolve_preload(None, Some("distrib")),
            Ok(vec![Preload::Package("distrib".into())])
        );
    }

    #[test]
    fn preload_defaults_to_ax_plots() {
        assert_eq!(resolve_preload(None, None), Ok(vec![Preload::AxPlots]));
        assert_eq!(resolve_preload(None, Some("")), Ok(vec![Preload::AxPlots]));
    }
}
