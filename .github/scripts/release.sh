#!/usr/bin/env bash
# Release of the tag $GITHUB_REF_NAME on GitHub or Gitea, used by .github/workflows/release.yml.
#
# Usage: release.sh draft              create the draft release, if there is none
#        release.sh upload FILE...     attach files to it (replaces files with the same name)
#        release.sh publish            make it public
# Needs TOKEN (the workflow token) and the GITHUB_* variables of the runner.
set -euo pipefail

: "${TOKEN:?}" "${GITHUB_REF_NAME:?}"
tag="$GITHUB_REF_NAME"
cmd="${1:?usage: $0 draft|upload|publish}"
shift

if [ "${GITEA_ACTIONS:-}" != true ]; then
  export GH_TOKEN="$TOKEN"
  case "$cmd" in
    draft) gh release view "$tag" >/dev/null 2>&1 \
      || gh release create "$tag" --draft --verify-tag --title "$tag" --generate-notes ;;
    upload) gh release upload "$tag" "$@" --clobber ;;
    publish) gh release edit "$tag" --draft=false ;;
    *) echo "unknown command: $cmd" >&2; exit 2 ;;
  esac
  exit
fi

api="$GITHUB_SERVER_URL/api/v1/repos/$GITHUB_REPOSITORY"
python=$(command -v python3 || command -v python)

call() { curl -fsS -H "Authorization: token $TOKEN" "$@"; }

# Prints the id of the item of the JSON list on stdin whose field $1 equals $2.
find_id() {
  "$python" -c 'import sys,json
print(next((i["id"] for i in json.load(sys.stdin) if i[sys.argv[1]] == sys.argv[2]), ""))' "$1" "$2" | tr -d '\r'
}

# Drafts are not served by tag, so look the release up in the list.
release_id() { call "$api/releases?limit=50" | find_id tag_name "$tag"; }

id=$(release_id)
case "$cmd" in
  draft)
    [ -n "$id" ] || call -X POST -H "Content-Type: application/json" "$api/releases" \
      -d "{\"tag_name\":\"$tag\",\"name\":\"$tag\",\"draft\":true}" >/dev/null
    ;;
  upload)
    : "${id:?no release for $tag}"
    for f in "$@"; do
      name=$(basename "$f")
      old=$(call "$api/releases/$id/assets" | find_id name "$name")
      [ -z "$old" ] || call -X DELETE "$api/releases/$id/assets/$old" >/dev/null
      call -X POST -F "attachment=@$f" "$api/releases/$id/assets?name=$name" >/dev/null
    done
    ;;
  publish)
    : "${id:?no release for $tag}"
    call -X PATCH -H "Content-Type: application/json" "$api/releases/$id" -d '{"draft":false}' >/dev/null
    ;;
  *) echo "unknown command: $cmd" >&2; exit 2 ;;
esac
