use nekoland_ui::{
    selfupdate,
    store::sources::{self, FlatpakScope},
};

pub(super) enum Package {
    /// Package name, installed version, available version.
    Apt(String, String, String),
    Flatpak(String),
    Brew(String),
    Snap(String),
}

#[derive(Default)]
pub(super) struct Updates {
    /// apt packages, with the versions they go from and to, and system Flatpaks.
    pub(super) admin: Vec<Package>,
    /// The person's own: Flatpaks and Homebrew.
    pub(super) user: Vec<Package>,
    pub(super) snaps: Vec<Package>,
    pub(super) next_snap_refresh: String,
    /// Nekoland's own, when main has a newer commit than the one installed.
    pub(super) nekoland: Option<selfupdate::Status>,
}

impl Updates {
    pub(super) fn package_count(&self) -> usize {
        self.admin.len() + self.user.len() + self.snaps.len()
    }

    pub(super) fn count(&self) -> usize {
        self.package_count() + usize::from(self.nekoland.is_some())
    }
}

pub(super) fn check() -> Updates {
    std::thread::scope(|scope| {
        let nekoland = scope.spawn(selfupdate::check);
        let apt = scope.spawn(sources::apt_updates);
        let system = scope.spawn(|| FlatpakScope::System.updates());
        let user = scope.spawn(|| FlatpakScope::User.updates());
        let brew = scope.spawn(sources::brew_updates);
        let snaps = scope.spawn(sources::snap_updates);

        let (snaps, next_snap_refresh) = snaps.join().unwrap_or_default();
        Updates {
            admin: apt
                .join()
                .unwrap_or_default()
                .into_iter()
                .map(|(name, old, new)| Package::Apt(name, old, new))
                .chain(
                    system
                        .join()
                        .unwrap_or_default()
                        .into_iter()
                        .map(Package::Flatpak),
                )
                .collect(),
            user: user
                .join()
                .unwrap_or_default()
                .into_iter()
                .map(Package::Flatpak)
                .chain(brew.join().unwrap_or_default().into_iter().map(Package::Brew))
                .collect(),
            snaps: snaps.into_iter().map(Package::Snap).collect(),
            next_snap_refresh,
            nekoland: nekoland
                .join()
                .ok()
                .and_then(Result::ok)
                .filter(|status| !status.is_current()),
        }
    })
}

pub(super) fn update_plan(found: &Updates) -> sources::Plan {
    let mut plan = sources::Plan::default();
    let apt: Vec<&str> = found
        .admin
        .iter()
        .filter_map(|pkg| match pkg {
            Package::Apt(name, ..) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    if !apt.is_empty() {
        let mut command: Vec<String> = sources::APT_GET
            .iter()
            .chain(&["install", "--only-upgrade"])
            .map(ToString::to_string)
            .collect();
        command.extend(apt.iter().map(ToString::to_string));
        plan.admin.push(command);
    }
    if found.admin.iter().any(|pkg| matches!(pkg, Package::Flatpak(_))) {
        plan.admin.push(FlatpakScope::System.update_command());
    }
    // The person's own go after the administrator's, so a failing brew does not hold back
    // the system's updates.
    if found.user.iter().any(|pkg| matches!(pkg, Package::Flatpak(_))) {
        plan.after.push(FlatpakScope::User.update_command());
    }
    if found.user.iter().any(|pkg| matches!(pkg, Package::Brew(_))) {
        plan.after.push(["brew", "upgrade"].map(String::from).to_vec());
    }
    if !found.snaps.is_empty() {
        plan.admin.push(["snap", "refresh"].map(String::from).to_vec());
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_updates_do_not_wait_on_the_persons() {
        let found = Updates {
            admin: vec![Package::Apt("curl".into(), "1".into(), "2".into())],
            user: vec![
                Package::Flatpak("org.gimp.GIMP".into()),
                Package::Brew("jq".into()),
            ],
            snaps: vec![Package::Snap("firefox".into())],
            ..Default::default()
        };
        let plan = update_plan(&found);
        let programs = |commands: &[Vec<String>]| -> Vec<String> {
            commands.iter().map(|command| command[0].clone()).collect()
        };
        assert!(plan.user.is_empty());
        assert!(plan.admin[0].ends_with(&["--only-upgrade".to_string(), "curl".to_string()]));
        assert_eq!(plan.admin.last().unwrap(), &["snap", "refresh"]);
        assert_eq!(programs(&plan.after), ["flatpak", "brew"]);
    }

    #[test]
    fn user_only_flatpak_never_requests_admin() {
        let found = Updates {
            user: vec![Package::Flatpak("org.example.App".into())],
            ..Default::default()
        };
        let plan = update_plan(&found);
        assert!(plan.admin.is_empty());
        assert_eq!(
            plan.after,
            [["flatpak", "update", "--user", "-y", "--noninteractive"]]
        );
    }

    #[test]
    fn flatpak_updates_run_once_per_scope() {
        let found = Updates {
            admin: vec![Package::Flatpak("a".into()), Package::Flatpak("b".into())],
            user: vec![Package::Flatpak("a".into())],
            ..Default::default()
        };
        assert_eq!(found.count(), 3);
        let plan = update_plan(&found);
        assert_eq!(
            plan.admin,
            [["flatpak", "update", "--system", "-y", "--noninteractive"]]
        );
        assert_eq!(
            plan.after,
            [["flatpak", "update", "--user", "-y", "--noninteractive"]]
        );
    }
}
