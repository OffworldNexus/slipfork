//! Run identity per Dockerfile-built image: the `USER` each sealed image boots as.
//!
//! Build and run cannot drift. The build resolves `ImageConfig.user` from the builder's planner over
//! `<Dockerfile>` plus the `Forkfile` args (`slipfork-image/src/runtime.rs`). The run asks the same
//! Dockerfile owner for [`DockerfileParser::final_user`] over those same two inputs, here. Both hand
//! that text to the one `Identity::resolve`. The sealed snapshot record is not a channel: a
//! `USER` written after the last `RUN` materializes no node that carries it, so nothing is read back
//! from `snapshots/*.json`.

use std::collections::BTreeMap;
use std::path::Path;

use slipfork_forkfile::FeatureSet;
use slipfork_forkfile::ast::Forkfile;
use slipfork_image::DockerfileParser;
use slipfork_world::{Identity, IdentityError, ImageNode};

/// A sealed-image identity failure: one cause line and the one remedy that fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IdentityFailure {
    cause: String,
    remedy: String,
}

impl IdentityFailure {
    fn new(cause: impl Into<String>, remedy: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            remedy: remedy.into(),
        }
    }

    /// The one-line cause (never carries a `next:` tail).
    pub(super) fn cause(&self) -> &str {
        &self.cause
    }

    /// The concrete fix, rendered as the failure's single `next:`.
    pub(super) fn remedy(&self) -> &str {
        &self.remedy
    }
}

impl From<IdentityError> for IdentityFailure {
    fn from(error: IdentityError) -> Self {
        Self::new(error.cause(), error.remedy())
    }
}

/// The final-stage `USER` of every Dockerfile-built image, derived once before the world boots.
///
/// A pulled (`from:`) image has no entry: it keeps Docker's `0:0` default. A Dockerfile image whose
/// source cannot be read or parsed holds its failure, so it never silently boots as root.
#[derive(Debug, Default)]
pub(super) struct ImageIdentities {
    users: BTreeMap<String, Result<Option<String>, IdentityFailure>>,
}

impl ImageIdentities {
    /// Reads each Dockerfile-built image's final-stage `USER` under the active feature set.
    pub(super) fn load(
        project: &Path,
        world: &str,
        scheme: &str,
        images: &[ImageNode],
        doc: &Forkfile,
        features: &FeatureSet,
    ) -> Self {
        let mut users = BTreeMap::new();
        for node in images {
            if node.from.is_some() {
                continue;
            }
            let user = Self::final_user_of(project, world, scheme, node, doc, features);
            users.insert(node.id.clone(), user);
        }
        Self { users }
    }

    fn final_user_of(
        project: &Path,
        world: &str,
        scheme: &str,
        node: &ImageNode,
        doc: &Forkfile,
        features: &FeatureSet,
    ) -> Result<Option<String>, IdentityFailure> {
        let unreadable = |reason: String| {
            IdentityFailure::new(
                format!("cannot resolve the `USER` of image `{}`: {reason}", node.id),
                "run `slipfork up` to rebuild this world",
            )
        };
        let paths = node
            .paths(project)
            .map_err(|refusal| unreadable(refusal.to_string()))?;
        let source = paths
            .read_dockerfile()
            .map_err(|error| unreadable(error.to_string()))?;
        let stages =
            DockerfileParser::parse(&source).map_err(|error| unreadable(error.to_string()))?;
        let target = doc.eval_image_stage_with(&node.id, features);
        let args = crate::world::build_args(doc, world, scheme, &node.id, features);
        DockerfileParser::final_user(&stages, target.as_deref(), &args)
            .map_err(|error| unreadable(error.to_string()))
    }

    /// The `USER` text a Dockerfile-built image boots as, verbatim; `None` is Docker's root default.
    #[cfg(test)]
    pub(super) fn user(&self, image: &str) -> Option<&str> {
        self.users.get(image)?.as_ref().ok()?.as_deref()
    }

    /// The identity a sealed head runs as: its image's `USER`, resolved against that head's rootfs.
    ///
    /// `None` names no image, which the boot never reaches (`built_for` refuses it first), and a
    /// pulled image has no entry; both run as Docker's root default.
    pub(super) fn identity(
        &self,
        image: Option<&str>,
        rootfs: &Path,
    ) -> Result<Identity, IdentityFailure> {
        let user = match image.and_then(|image| self.users.get(image)) {
            None => None,
            Some(Ok(user)) => user.as_deref(),
            Some(Err(failure)) => return Err(failure.clone()),
        };
        Identity::resolve(rootfs, user).map_err(IdentityFailure::from)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use slipfork_world::{Identity, ImageNode};
    use tempfile::TempDir;

    use super::ImageIdentities;

    fn image(id: &str, from: Option<&str>, line: u32) -> ImageNode {
        ImageNode {
            id: id.to_owned(),
            directory: "ai".into(),
            dockerfile: None,
            from: from.map(str::to_owned),
            line,
        }
    }

    #[test]
    fn a_dockerfile_image_maps_to_its_final_user_and_a_pulled_image_to_root() {
        let project = TempDir::new_in("/var/tmp").expect("real disk project");
        let context = project.path().join("ai");
        fs::create_dir_all(&context).expect("create the build context");
        fs::write(
            context.join("Dockerfile"),
            "FROM python:3.13-slim\nRUN true\nUSER 1000:1000\n",
        )
        .expect("write the Dockerfile");
        let checked = slipfork_forkfile::compile_unrooted("# forkfile: 0.1\n\n")
            .expect("compile the fixture");
        let images = vec![
            image("api", None, 1),
            image("base", Some("python:3.13-slim"), 2),
        ];
        let features = checked.document.default_features();
        let identities = ImageIdentities::load(
            project.path(),
            "web",
            "http",
            &images,
            &checked.document,
            &features,
        );

        assert_eq!(identities.user("api"), Some("1000:1000"));
        assert_eq!(
            identities
                .identity(Some("api"), project.path())
                .expect("a numeric USER"),
            Identity {
                uid: 1000,
                gid: 1000
            }
        );
        assert_eq!(identities.user("base"), None, "a pulled image is root");
        assert_eq!(identities.user("unknown"), None);
        assert_eq!(
            identities
                .identity(Some("base"), project.path())
                .expect("a pulled image is root"),
            Identity::ROOT
        );
    }

    /// An unresolvable `USER` fails closed with the account and the image's own remedy, and a
    /// Dockerfile that no longer reads never boots as root.
    #[test]
    fn an_unknown_user_and_an_unreadable_dockerfile_fail_closed() {
        let project = TempDir::new_in("/var/tmp").expect("real disk project");
        let context = project.path().join("ai");
        fs::create_dir_all(context.join("etc")).expect("create the rootfs stand-in");
        fs::write(
            context.join("etc/passwd"),
            "root:x:0:0:root:/root:/bin/sh\n",
        )
        .expect("write the image passwd");
        fs::write(
            context.join("Dockerfile"),
            "FROM python:3.13-slim\nUSER ghost\n",
        )
        .expect("write the Dockerfile");
        let checked = slipfork_forkfile::compile_unrooted("# forkfile: 0.1\n\n")
            .expect("compile the fixture");
        let features = checked.document.default_features();
        let mut gone = image("gone", None, 2);
        gone.directory = "missing".into();
        let images = vec![image("api", None, 1), gone];
        let identities = ImageIdentities::load(
            project.path(),
            "web",
            "http",
            &images,
            &checked.document,
            &features,
        );

        let error = identities
            .identity(Some("api"), &context)
            .expect_err("a USER with no passwd entry must fail closed");
        assert!(
            error.cause().contains("`ghost`") && error.cause().contains("/etc/passwd"),
            "the cause names the account and its file: {}",
            error.cause()
        );
        assert!(error.remedy().contains("useradd"), "{}", error.remedy());

        let error = identities
            .identity(Some("gone"), &context)
            .expect_err("a Dockerfile that never existed must not boot as root");
        assert!(error.cause().contains("`gone`"), "{}", error.cause());
        assert!(error.remedy().contains("slipfork up"), "{}", error.remedy());
    }
}
