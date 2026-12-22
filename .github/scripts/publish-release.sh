# 빌드한 커밋과 원격 태그의 커밋이 같을 때만 실행 파일을 릴리스한다.
set -euo pipefail
fail() { printf '%s\n' "$*" >&2; exit 1; }

ref="refs/tags/$TAG"
[[ -n "$TAG" && "$TAG" != -* ]] && git check-ref-format "$ref" || fail "잘못된 릴리스 태그: $TAG"
built=$(git rev-parse HEAD)
expected=$(git rev-parse --verify "${GITHUB_SHA}^{commit}")
[[ "$built" == "$expected" ]] || fail "체크아웃한 커밋($built)이 실행 대상($expected)과 다릅니다."

if git ls-remote --exit-code --refs origin "$ref" >/dev/null; then
  : # 기존 태그는 아래에서 커밋을 확인한다. 덮어쓰지 않는다.
else
  status=$?
  [[ $status == 2 && "$GITHUB_EVENT_NAME" == workflow_dispatch ]] || fail "원격 태그 $TAG 확인 실패 (git $status)"
  # 새 태그만 생성하는 API. 그 사이 다른 실행이 같은 이름을 선점하면 덮어쓰지 않고 중단한다.
  gh api -X POST "repos/$GITHUB_REPOSITORY/git/refs" -f "ref=$ref" -f "sha=$built" >/dev/null
fi
git fetch --quiet --no-tags origin "$ref"
tagged=$(git rev-parse --verify 'FETCH_HEAD^{commit}')
[[ "$tagged" == "$built" ]] || fail "태그 $TAG($tagged)가 빌드한 커밋($built)과 다릅니다."

flags=()
case "$TAG" in *-*) flags+=(--prerelease) ;; esac
notes="Windows 10 이상에서 Taxass.exe를 받아 실행하세요. 설치는 필요 없습니다.
서명하지 않은 실행 파일이라 처음 실행할 때 SmartScreen 경고가 나오면 '추가 정보' → '실행'을 누르세요."
# 앱의 업데이트(crates/app/src/update.rs)가 읽는다. time은 build.rs의 TAXASS_TIME과 같은 커밋 시각이다.
exe=target/release/Taxass.exe
printf '{"tag":"%s","time":%s,"size":%s,"sha256":"%s"}\n' "$TAG" "$(git show -s --format=%ct HEAD)" \
  "$(wc -c <"$exe" | tr -d ' ')" "$(sha256sum <"$exe" | cut -d' ' -f1)" >target/release/update.json
gh release create "$TAG" "$exe" target/release/update.json --verify-tag --title "Taxass $TAG" --notes "$notes" "${flags[@]}"
