#!/usr/bin/env bash
# Validate the published release source before the job with Apple secrets starts.
set -Eeuo pipefail

version="$1"
base="$2"
[[ "$version" =~ ^(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})$ && "$version" != 0.0.0 ]] || {
    echo 'Enter a published numeric release version, for example 0.1.0.' >&2
    exit 1
}
tag="v$version"

published_tag="$(gh api "repos/$GITHUB_REPOSITORY/releases/tags/$tag" \
    --jq 'select(.draft == false and .published_at != null) | .tag_name')"
[[ "$published_tag" == "$tag" ]] || { echo "No published GitHub release for $tag." >&2; exit 1; }
tag_object="$(git rev-parse --verify "refs/tags/$tag")"
remote_object="$(gh api "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag" --jq '.object.sha')"
[[ "$tag_object" == "$remote_object" ]] || { echo "The $tag ref changed during verification." >&2; exit 1; }
commit="$(git rev-parse --verify "$tag_object^{commit}")"

# Manual releases tag main. Nightlies put only the version and generated Welcome notebook
# on a dedicated, one-parent release commit. Bound provenance to the dispatch's main snapshot.
if ! git merge-base --is-ancestor "$commit" "$base"; then
    read -r -a ancestry <<<"$(git rev-list --parents -n 1 "$commit")"
    if [[ ${#ancestry[@]} != 2 ]] || ! git merge-base --is-ancestor "${ancestry[1]}" "$base"; then
        echo "The $tag commit must come from main or be a nightly release commit based on main." >&2
        exit 1
    fi
    unexpected="$(git diff --name-only "${ancestry[1]}" "$commit" -- . \
        ':(exclude)Cargo.toml' ':(exclude)Cargo.lock' ':(exclude)docs/demo/DemoNotebook/**')"
    [[ -z "$unexpected" ]] || { echo "The $tag commit changes files outside the nightly release paths." >&2; exit 1; }
    python3 - "${ancestry[1]}" "$commit" <<'PYMANIFEST'
import subprocess
import sys
import tomllib

base, release = sys.argv[1:]

def git_toml(commit, path):
    return tomllib.loads(subprocess.check_output(["git", "show", f"{commit}:{path}"], text=True))

base_manifest = git_toml(base, "Cargo.toml")
release_manifest = git_toml(release, "Cargo.toml")
old_version = base_manifest["workspace"]["package"].pop("version")
new_version = release_manifest["workspace"]["package"].pop("version")
if base_manifest != release_manifest:
    sys.exit("The nightly release may change only the workspace version in Cargo.toml.")

base_lock = git_toml(base, "Cargo.lock")
release_lock = git_toml(release, "Cargo.lock")
for lock, workspace_version in ((base_lock, old_version), (release_lock, new_version)):
    for package in lock["package"]:
        if "source" not in package and package["version"] == workspace_version:
            package["version"] = "workspace-version"
if base_lock != release_lock:
    sys.exit("The nightly release may change only workspace package versions in Cargo.lock.")
PYMANIFEST
fi
actual="$(git show "$commit:Cargo.toml" | python3 -c \
    'import sys, tomllib; print(tomllib.loads(sys.stdin.read())["workspace"]["package"]["version"])')"
[[ "$actual" == "$version" ]] || { echo "Workspace version $actual does not match $tag." >&2; exit 1; }
git cat-file -e "$commit:ios/testflight-metadata.sh" 2>/dev/null || {
    echo "The $tag source predates the App Store packaging scripts." >&2
    exit 1
}

printf 'commit=%s\nversion=%s\n' "$commit" "$version" >> "$GITHUB_OUTPUT"
printf 'Verified published release %s at %s.\n' "$tag" "$commit"
