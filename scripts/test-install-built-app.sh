#!/usr/bin/env bash
# Hermetic install-transaction tests: never inspect/stop a real LU process or
# touch /Applications/LU.app.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=scripts/install-built-app.sh
source "$SCRIPT_DIR/install-built-app.sh"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/lu-install-test.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT

write_fake_app() {
    local root="$1"
    mkdir -p "$root/Contents/MacOS"
    printf 'payload' > "$root/Contents/MacOS/LU"
    cat > "$root/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>io.libraxis.oh-my-lu</string>
  <key>CFBundleShortVersionString</key>
  <string>0.0.0-test</string>
  <key>CFBundleVersion</key>
  <string>1</string>
</dict>
</plist>
PLIST
    touch "$root/trusted"
}

lu_install_verify_signature() { [[ -f "$1/trusted" ]]; }
lu_install_copy() { /bin/cp -R "$1" "$2"; }
lu_install_move() { /bin/mv "$1" "$2"; }
lu_install_rmdir() { /bin/rmdir "$@"; }
lu_install_assert_idle() {
    idle_calls=$((idle_calls + 1))
    [[ "$busy_call" != "$idle_calls" ]]
}

setup_case() {
    case_root="$fixture/$1"
    mkdir -p "$case_root/apps" "$case_root/trash"
    : > "$case_root/trash-attempts"
    write_fake_app "$case_root/source.app"
    write_fake_app "$case_root/apps/LU.app"
    printf old > "$case_root/apps/LU.app/Contents/MacOS/LU"
    printf new > "$case_root/source.app/Contents/MacOS/LU"
    idle_calls=0
    busy_call=0
    lu_install_trash() {
        local entry
        printf '%s\n' "$1" >> "$case_root/trash-attempts"
        entry="$(/usr/bin/mktemp -d "$case_root/trash/.entry.XXXXXX")"
        /bin/mv "$1" "$entry/$(basename "$1")"
    }
}
assert_old() { [[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == old ]]; }
assert_no_transaction_capsules() {
    [[ -z "$(find "$case_root/apps" -maxdepth 1 -name '.lu-install.*' -print -quit)" ]]
}
assert_no_rollback_root_in_apps() { [[ ! -e "$case_root/apps/rollback" ]]; }
assert_no_lock() { [[ ! -e "$case_root/apps/.lu-install-lock" ]]; }
assert_trash_attempts() { [[ "$(wc -l < "$case_root/trash-attempts" | tr -d ' ')" == "$1" ]]; }
assert_generated_candidate_trashed() {
    local candidate
    candidate="$(find "$case_root/trash" -path '*/Contents/MacOS/LU' -print -quit)"
    [[ -n "$candidate" ]]
    [[ "$(cat "$candidate")" == new ]]
}
assert_trash_has_payload() {
    local expected="$1" payload
    while IFS= read -r payload; do
        [[ "$(cat "$payload")" == "$expected" ]] && return 0
    done < <(find "$case_root/trash" -path '*/Contents/MacOS/LU' -print)
    return 1
}
reject_install() {
    if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
        printf 'FAIL: unsafe installation unexpectedly succeeded\n' >&2
        exit 1
    fi
    assert_old
    assert_no_lock
    assert_no_transaction_capsules
}

setup_case initially_busy
busy_call=1
reject_install

# A surviving lock is never reclaimed automatically. It may follow SIGKILL or
# power loss, so the caller must inspect recovery data before manual removal.
setup_case preexisting_lock_is_fail_closed
mkdir "$case_root/apps/.lu-install-lock"
if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
    printf 'FAIL: pre-existing lock unexpectedly allowed installation\n' >&2
    exit 1
fi
assert_old
[[ -d "$case_root/apps/.lu-install-lock" ]]
assert_no_transaction_capsules

setup_case becomes_busy_during_copy
busy_call=2
reject_install

setup_case wrong_bundle_id
/usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier com.example.stranger' \
    "$case_root/source.app/Contents/Info.plist"
# restore verify_signature override still in place; identity check should fire first
reject_install

setup_case upstream_bundle_at_destination
/usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier com.purpledoubled.locally-uncensored' \
    "$case_root/apps/LU.app/Contents/Info.plist"
reject_install

setup_case copy_failure
lu_install_copy() { return 1; }
reject_install
lu_install_copy() { /bin/cp -R "$1" "$2"; }

setup_case rejected_installed_payload
lu_install_verify_signature() { return 1; }
reject_install
lu_install_verify_signature() { [[ -f "$1/trusted" ]]; }

setup_case successful_swap
lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
assert_no_lock
assert_no_transaction_capsules
assert_no_rollback_root_in_apps
assert_trash_has_payload old

# A second upgrade must leave no adjacent capsule or durable rollback root.
printf newer > "$case_root/source.app/Contents/MacOS/LU"
lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == newer ]]
assert_no_lock
assert_no_transaction_capsules
assert_no_rollback_root_in_apps
assert_trash_has_payload old
assert_trash_has_payload new

# Initial install has no previous user bundle and still removes its capsule.
setup_case initial_install
/bin/rm -rf "$case_root/apps/LU.app"
lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
assert_no_lock
assert_no_transaction_capsules
assert_no_rollback_root_in_apps

# A candidate rejected after promotion restores the original and sends only the
# generated failed candidate capsule to the fixture-owned Trash.
setup_case signature_rejection_rolls_back
lu_install_verify_signature() { [[ "$(cat "$1/Contents/MacOS/LU")" != new ]]; }
reject_install
assert_generated_candidate_trashed
lu_install_verify_signature() { [[ -f "$1/trusted" ]]; }

# A second TERM while rollback is moving the invalid candidate aside is ignored
# by the finalizer. The original must restore and the lock must still release.
setup_case second_term_during_rollback_restores_original
lu_install_verify_signature() { [[ "$(cat "$1/Contents/MacOS/LU")" != new ]]; }
lu_install_move() {
    if [[ "$1" == "$case_root/apps/LU.app" && "$2" == */Failed-LU.app ]]; then
        # Bash 3.2 lacks BASHPID. This child's parent is the installer
        # subshell currently executing the move seam.
        /bin/sh -c 'kill -TERM "$PPID"'
    fi
    /bin/mv "$1" "$2"
}
reject_install
assert_generated_candidate_trashed
lu_install_move() { /bin/mv "$1" "$2"; }
lu_install_verify_signature() { [[ -f "$1/trusted" ]]; }

# Simulate candidate promotion failing after the previous app has moved. The
# original is the only app left in fake Applications; the copied candidate is
# in fixture Trash and no capsule survives.
setup_case promotion_failure_rolls_back
lu_install_move() {
    if [[ "$1" == "$case_root/apps/.lu-install."*/LU.app && "$1" != */previous/* && "$2" == "$case_root/apps/LU.app" ]]; then
        return 1
    fi
    /bin/mv "$1" "$2"
}
reject_install
assert_generated_candidate_trashed
lu_install_move() { /bin/mv "$1" "$2"; }

# A failed old-bundle move leaves the staged candidate in the capsule. That
# proves destination is still the original and must never be trashed.
setup_case old_move_failure_preserves_original
lu_install_move() {
    if [[ "$1" == "$case_root/apps/LU.app" && "$2" == */previous/LU.app ]]; then
        return 1
    fi
    /bin/mv "$1" "$2"
}
reject_install
assert_generated_candidate_trashed
lu_install_move() { /bin/mv "$1" "$2"; }

# Exercise the same layout through the signal trap: TERM is delivered before
# old-bundle promotion, so the staged candidate remains and old stays installed.
setup_case term_before_old_move_preserves_original
lu_install_move() {
    if [[ "$1" == "$case_root/apps/LU.app" && "$2" == */previous/LU.app ]]; then
        /bin/sh -c 'kill -TERM "$PPID"'
        return 1
    fi
    /bin/mv "$1" "$2"
}
reject_install
assert_generated_candidate_trashed
lu_install_move() { /bin/mv "$1" "$2"; }

# A receipt error is reported, but the verified destination stays installed and
# the prior user bundle is still moved to the fixture-owned Trash.
setup_case receipt_error_keeps_verified_destination
lu_install_receipt() { return 1; }
if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
    printf 'FAIL: receipt error unexpectedly succeeded\n' >&2
    exit 1
fi
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
assert_no_lock
assert_no_transaction_capsules
assert_trash_has_payload old
lu_install_receipt() { :; }

# A Trash failure cannot delete the validated destination or the sole previous
# bundle. It leaves the exact recovery location in the adjacent capsule.
setup_case trash_error_preserves_previous
lu_install_trash() {
    printf '%s\n' "$1" >> "$case_root/trash-attempts"
    return 1
}
if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
    printf 'FAIL: Trash error unexpectedly succeeded\n' >&2
    exit 1
fi
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
assert_no_lock
previous="$(find "$case_root/apps" -path '*/previous/LU.app/Contents/MacOS/LU' -print -quit)"
[[ "$(cat "$previous")" == old ]]
assert_trash_attempts 1
lu_install_trash() {
    local entry
    printf '%s\n' "$1" >> "$case_root/trash-attempts"
    entry="$(/usr/bin/mktemp -d "$case_root/trash/.entry.XXXXXX")"
    /bin/mv "$1" "$entry/$(basename "$1")"
}

# A signal after candidate verification but before previous-bundle disposal
# keeps the verified destination, still sends the previous bundle to Trash, and
# leaves no capsule because rollback is no longer needed.
setup_case term_after_verification_keeps_destination
lu_install_receipt() {
    /bin/sh -c 'kill -TERM "$PPID"'
    return 0
}
if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
    printf 'FAIL: post-verification TERM unexpectedly succeeded\n' >&2
    exit 1
fi
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
assert_no_lock
assert_no_transaction_capsules
assert_trash_has_payload old

# A final lock removal failure is observable even though the candidate and
# cleanup succeeded. The fake lock is left for the fixture teardown only.
setup_case final_lock_removal_failure_is_nonzero
lu_install_rmdir() {
    if [[ "$1" == "$case_root/apps/.lu-install-lock" ]]; then
        return 1
    fi
    /bin/rmdir "$@"
}
if lu_install_built_app "$case_root/source.app" "$case_root/apps/LU.app"; then
    printf 'FAIL: final lock removal failure unexpectedly succeeded\n' >&2
    exit 1
fi
[[ "$(cat "$case_root/apps/LU.app/Contents/MacOS/LU")" == new ]]
[[ -d "$case_root/apps/.lu-install-lock" ]]
assert_no_transaction_capsules
lu_install_rmdir() { /bin/rmdir "$@"; }

printf 'install-built-app tests passed\n'
