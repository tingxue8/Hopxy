#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

read -r -a extensions <<< "$PACKAGE_EXTENSIONS"
prefix="Hopxy_${RELEASE_TAG#v}_"
packages=()
for extension in "${extensions[@]}"; do
  matches=(release-assets/"$prefix"*."$extension")
  if ((${#matches[@]} != 1)); then
    echo "::error::Expected one .$extension installer for $RELEASE_TAG."
    exit 1
  fi
  packages+=("${matches[0]}")
done
if ((${#packages[@]} == 0)); then
  echo '::error::No installers were selected for release.'
  exit 1
fi

verify_tag() {
  local remote
  remote=$(gh api "repos/$GH_REPO/git/ref/tags/$RELEASE_TAG" --jq .object.sha)
  if [[ "$remote" != "$RELEASE_TAG_OBJECT" ]]; then
    echo "::error::$RELEASE_TAG moved while this run was building."
    exit 1
  fi
}

release_id() {
  gh release view "$RELEASE_TAG" --json databaseId --jq .databaseId
}

verify_tag
if ! id=$(release_id 2>/dev/null); then
  gh release create "$RELEASE_TAG" --draft --verify-tag --generate-notes --title "Hopxy $RELEASE_TAG"
  id=$(release_id)
fi
release_endpoint="repos/$GH_REPO/releases/$id"
release=$(gh api "$release_endpoint")
expected='{}'

for package in "${packages[@]}"; do
  name=${package##*/}
  digest="sha256:$(sha256sum -- "$package" | cut -d ' ' -f 1)"
  replacement_name="${name%.*}-${digest#sha256:}.${name##*.}"

  # Keep a previous installer available until its replacement has finished uploading.
  if jq -e --arg name "$name" --arg replacement "$replacement_name" --arg digest "$digest" '
    any(.assets[]; (.name == $name and .state == "uploaded" and .digest != $digest)
      or (.name == $replacement and .state == "uploaded" and .digest == $digest))
  ' <<< "$release" >/dev/null; then
    name=$replacement_name
  fi
  if ! jq -e --arg name "$name" --arg digest "$digest" '
    any(.assets[]; .name == $name and .state == "uploaded" and .digest == $digest)
  ' <<< "$release" >/dev/null; then
    incomplete=$(jq -r --arg name "$name" '.assets[] | select(.name == $name and .state == "starter") | .id' <<< "$release")
    if [[ -n "$incomplete" ]]; then
      gh api --method DELETE "repos/$GH_REPO/releases/assets/$incomplete"
    fi
    if [[ "$name" != "${package##*/}" ]]; then
      cp -- "$package" "release-assets/$name"
      package="release-assets/$name"
    fi
    gh release upload "$RELEASE_TAG" "$package"
  fi
  expected=$(jq -c --arg name "$name" --arg digest "$digest" '.[$name] = $digest' <<< "$expected")
done

release=$(gh api "$release_endpoint")
if ! jq -e --argjson expected "$expected" '
  .assets as $assets
  | all($expected | to_entries[]; . as $entry
      | any($assets[]; .name == $entry.key and .state == "uploaded" and .digest == $entry.value))
' <<< "$release" >/dev/null; then
  echo "::error::GitHub did not return all verified installers for $RELEASE_TAG."
  exit 1
fi

verify_tag
stale=$(jq -r --arg prefix "$prefix" --argjson expected "$expected" '
  .assets[] | select((.name | startswith($prefix) and test("\\.(dmg|exe|deb)$"))
    and ($expected[.name] == null)) | .id
' <<< "$release")
while IFS= read -r asset_id; do
  if [[ -n "$asset_id" ]]; then
    gh api --method DELETE "repos/$GH_REPO/releases/assets/$asset_id"
  fi
done <<< "$stale"

if jq -e .draft <<< "$release" >/dev/null; then
  gh release edit "$RELEASE_TAG" --draft=false
fi
gh api "$release_endpoint" | jq -er 'select(.draft == false) | .html_url'
