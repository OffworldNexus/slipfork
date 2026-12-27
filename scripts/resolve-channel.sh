#!/usr/bin/env bash
# Decides one packaging run's channel, version and publish gate. `packages.yml` and
# `npm.yml` both call this, so the two release graphs cannot disagree about a run.
#
# Reads the GitHub event: EVENT_NAME, REF, REF_TYPE, REF_NAME, REHEARSAL, RUN_NUMBER and
# COMMIT_SHA. Writes base, channel, version, date, sha7 and should_publish to $GITHUB_OUTPUT.
set -euo pipefail
base=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$base" ] || { echo "::error::Cargo.toml has no workspace version; next: add version = \"0.1.0\" under [workspace.package]"; exit 1; }
sha7=${COMMIT_SHA:0:7}
date=$(date -u +%Y%m%d)
channel=nightly
publish=false

case "$EVENT_NAME" in
  push)
    [ "$REF_TYPE" = tag ] || { echo "::error::packages pushes must be v* tags"; exit 1; }
    channel=stable
    [ "$REF_NAME" = "v$base" ] ||
      { echo "::error::tag $REF_NAME does not match the workspace version v$base"; exit 1; }
    # actions/checkout force-updates the local tag ref to the commit, so the local
    # ref is always lightweight. Ask the remote for the peeled entry instead: it
    # exists only for annotated tags.
    [ -n "$(git ls-remote origin "refs/tags/$REF_NAME^{}")" ] ||
      { echo "::error::$REF_NAME is a lightweight tag; next: git tag -a --cleanup=verbatim $REF_NAME"; exit 1; }
    publish=true
    ;;
  schedule)
    [ "$REF" = refs/heads/develop ] ||
      { echo "::error::nightlies are cut from develop (this run is $REF); next: merge to develop"; exit 1; }
    channel=nightly
    publish=true
    ;;
  workflow_dispatch)
    if [ "$REHEARSAL" = "false" ]; then
      if [ "$REF_TYPE" = tag ]; then
        channel=stable
        [ "$REF_NAME" = "v$base" ] ||
          { echo "::error::tag $REF_NAME does not match the workspace version v$base"; exit 1; }
        # actions/checkout force-updates the local tag ref to the commit, so the local
        # ref is always lightweight. Ask the remote for the peeled entry instead: it
        # exists only for annotated tags.
        [ -n "$(git ls-remote origin "refs/tags/$REF_NAME^{}")" ] ||
          { echo "::error::$REF_NAME is a lightweight tag; next: git tag -a --cleanup=verbatim $REF_NAME"; exit 1; }
      else
        [ "$REF" = refs/heads/develop ] ||
          { echo "::error::publishing nightlies requires develop (this run is $REF); next: dispatch a rehearsal on this ref, or publish from develop"; exit 1; }
        channel=nightly
      fi
      publish=true
    else
      # A rehearsal runs the whole matrix on ANY ref and never publishes.
      channel=nightly
      publish=false
    fi
    ;;
  pull_request)
    channel=nightly
    publish=false
    ;;
  *)
    echo "::error::unsupported event $EVENT_NAME"
    exit 1
    ;;
esac

if [ "$channel" = nightly ]; then
  version=$(uv run --no-project scripts/release_stamp.py stamp \
    --field version --base "$base" --channel nightly \
    --date "$date" --run "$RUN_NUMBER" --sha "$sha7")
else
  version=$base
fi
{
  echo "base=$base"
  echo "channel=$channel"
  echo "version=$version"
  echo "date=$date"
  echo "sha7=$sha7"
  echo "should_publish=$publish"
} >>"$GITHUB_OUTPUT"
echo "release: $channel $version (publish: $publish)"
