//! `image` and build-time `arg` declarations, and the folder every `image` builds from.

use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics};
use crate::parser::Parser;
use crate::span::Span;
use crate::token::TokenKind;

impl Image {
    /// The build context exactly as written, relative to the `Forkfile`'s folder: a declared `Dir` is
    /// the path as typed, the implicit `image <id> { ... }` is `./<id>`, and a `from <ref>` pull has
    /// no context, so `.`. Callers that need a normalised path clean it themselves.
    #[must_use]
    pub fn context_dir(&self) -> PathBuf {
        match &self.source {
            ImageSource::Dir(dir) => PathBuf::from(dir),
            ImageSource::Implicit => PathBuf::from(format!("./{}", self.id)),
            ImageSource::From(_) => PathBuf::from("."),
        }
    }
}

/// Refuses every implicit `image <id>` whose `./<id>` is not a folder under `project`, one
/// diagnostic per image on its id token. Only `compile_in` calls this, so `fmt` and
/// `compile_unrooted` never read the disk.
pub(crate) fn refuse_missing_folders(doc: &Forkfile, project: &Path) -> Result<(), Diagnostics> {
    let mut images = Vec::new();
    for item in &doc.items.items {
        collect_images(item, &mut images);
    }
    let mut diagnostics = Diagnostics::new();
    for image in images {
        if !matches!(image.source, ImageSource::Implicit) {
            continue;
        }
        let context = image.context_dir();
        let folder = project.join(&context);
        if folder.is_dir() {
            continue;
        }
        let message = if folder.exists() {
            format!("`./{}` is a file, not the image folder", image.id)
        } else {
            format!("image `{}` has no folder `./{}`", image.id, image.id)
        };
        diagnostics.push(Diagnostic::new(
            image.id_span,
            message,
            format!(
                "create ./{0}, or name the folder: image {0} <dir> {{",
                image.id
            ),
        ));
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics)
    }
}

/// Refuses every `@bun` command whose image folder has neither `bun.lock` nor `bun.lockb` in it or in
/// a folder above it up to `project`: one diagnostic per image, on the `@bun` command's own span. Only
/// `compile_in` calls this. The walk is static, so a command behind an `on` branch that is off refuses
/// too, as the folder test does.
pub(crate) fn refuse_missing_lockfiles(doc: &Forkfile, project: &Path) -> Result<(), Diagnostics> {
    let mut images = Vec::new();
    for item in &doc.items.items {
        collect_images(item, &mut images);
    }
    let mut diagnostics = Diagnostics::new();
    for image in images {
        let commands = crate::gate::declared_commands(&image.body.items);
        let dir = crate::boot::clean(&image.context_dir());
        for command in commands {
            let Some(tool) = command
                .tool
                .as_ref()
                .and_then(|tool| crate::boot::PrequelTool::lookup(&tool.name))
            else {
                continue;
            };
            if !tool.requires_lockfile || tool.find_workspace(project, &dir).is_some() {
                continue;
            }
            let names: Vec<String> = tool
                .lockfile_names()
                .map(|name| format!("`{name}`"))
                .collect();
            let folder = if dir.as_os_str() == "." {
                "the project root".to_owned()
            } else {
                format!("./{}", dir.display())
            };
            diagnostics.push(Diagnostic::new(
                command.span,
                format!(
                    "`@{}` needs {} in {folder} or a folder above it",
                    tool.name,
                    names.join(" or ")
                ),
                format!(
                    "run `{}` once in {folder} and commit the lockfile it writes",
                    tool.install
                ),
            ));
            break;
        }
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics)
    }
}

/// Every `image` declared under `item`, including those inside `on` branches. The folder test is
/// static, so an image behind a feature that is off still refuses a missing folder.
fn collect_images<'a>(item: &'a TopItem, images: &mut Vec<&'a Image>) {
    match item {
        TopItem::Image(image) => images.push(image),
        TopItem::On(on) => on.for_each_branch(&mut |body| match body {
            OnBody::Inline(inner) => collect_images(inner, images),
            OnBody::Block(block) => {
                for inner in &block.items {
                    collect_images(inner, images);
                }
            }
        }),
        _ => {}
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn parse_image(&mut self, span: Span) -> Result<Image, Diagnostic> {
        let id_span = self.current_span()?;
        let id = self.expect_ident(
            "an image id",
            "write `image <id> <dir>` or `image <id> from <ref>`",
        )?;
        let source = if self.next_is('{') {
            ImageSource::Implicit
        } else {
            let (word, _) = self.raw_word().map_err(|_| {
                Diagnostic::new(
                    id_span,
                    "expected an image directory or `from <ref>`",
                    "write `image <id> <dir>` or `image <id> from <ref>`",
                )
            })?;
            if word == "from" {
                let (reference, _) = self.raw_word()?;
                ImageSource::From(reference)
            } else {
                ImageSource::Dir(word)
            }
        };
        let body = self.parse_block(|parser| parser.parse_image_item())?;
        Ok(Image {
            id,
            id_span,
            source,
            body,
            span,
        })
    }

    fn parse_image_item(&mut self) -> Result<ImageItem, Diagnostic> {
        let token = self.bump()?;
        let span = token.span;
        let name = match token.kind {
            TokenKind::Ident(name) => name,
            other => {
                return Err(Diagnostic::new(
                    token.span,
                    format!("expected an image property, found {}", other.describe()),
                    "use `service`, `env`, `arg`, `stage`, `use env`, `dockerfile`, `workdir`, `before-start`, or `on`",
                ));
            }
        };
        match name.as_str() {
            "dockerfile" => {
                let (path, _) = self.raw_word()?;
                Ok(ImageItem::Dockerfile(path))
            }
            "stage" => self
                .expect_ident("a stage name", "write `stage <name>`")
                .map(ImageItem::Stage),
            "workdir" => {
                let (path, _) = self.raw_word()?;
                Ok(ImageItem::Workdir(path))
            }
            "arg" => {
                let value = self.bump()?;
                let key_span = value.span;
                match value.kind {
                    TokenKind::LBrace => {
                        let args = self.parse_block_body(|parser| parser.parse_arg())?;
                        Ok(ImageItem::ArgBlock(ArgBlock { args, span }))
                    }
                    TokenKind::Ident(key) => {
                        self.expect_punct(TokenKind::Eq, "`=`", "write `arg KEY = <expr>`")?;
                        let value = self.parse_expr()?;
                        Ok(ImageItem::Arg(ArgDecl {
                            key,
                            key_span,
                            value,
                            span,
                        }))
                    }
                    other => Err(Diagnostic::new(
                        value.span,
                        format!(
                            "expected an argument name or `{{`, found {}",
                            other.describe()
                        ),
                        "write `arg KEY = <expr>` or `arg { KEY = <expr> }`",
                    )),
                }
            }
            "use" => {
                let keyword = self.expect_ident("`env`", "write `use env <group>`")?;
                if keyword != "env" {
                    return Err(Diagnostic::new(
                        span,
                        format!("expected `env` after `use`, found `{keyword}`"),
                        "write `use env <group>`",
                    ));
                }
                self.expect_ident("an env group", "write `use env <group>`")
                    .map(ImageItem::UseEnv)
            }
            "env" => {
                self.expect_punct(TokenKind::LBrace, "`{`", "write `env { KEY = <expr> }`")?;
                let entries = self.parse_block_body(|parser| parser.parse_env_item())?;
                Ok(ImageItem::Env(EnvBlock { entries, span }))
            }
            "before-start" => self.parse_hook(true, span).map(ImageItem::BeforeStart),
            "pre-deploy" => self.parse_hook(false, span).map(ImageItem::PreDeploy),
            "post-deploy" => self.parse_hook(false, span).map(ImageItem::PostDeploy),
            "failed-deploy" => self.parse_hook(false, span).map(ImageItem::FailedDeploy),
            "service" => self.parse_service(span).map(ImageItem::Service),
            "on" => self
                .parse_on_after_keyword(span, &mut |parser: &mut Self| parser.parse_image_item())
                .map(ImageItem::On),
            other => Err(Diagnostic::new(
                span,
                format!("unknown image property `{other}`"),
                "use `service`, `env`, `arg`, `stage`, `use env`, `dockerfile`, `workdir`, `before-start`, or `on`",
            )),
        }
    }

    fn parse_arg(&mut self) -> Result<ArgDecl, Diagnostic> {
        let span = self.current_span()?;
        let (key, key_span) =
            self.expect_ident_spanned("an argument name", "write `KEY = <expr>`")?;
        self.expect_punct(TokenKind::Eq, "`=`", "write `KEY = <expr>`")?;
        let value = self.parse_expr()?;
        Ok(ArgDecl {
            key,
            key_span,
            value,
            span,
        })
    }
}
