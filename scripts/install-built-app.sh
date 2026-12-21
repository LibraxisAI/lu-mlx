#!/usr/bin/env bash
# Install an existing LU .app into /Applications without interrupting a live
# session. Sourceable so the transaction can be tested inside a fixture root
# (see scripts/test-install-built-app.sh) — those tests never touch the real
# /Applications/LU.app.
#
# WHY the idle check: replacing a running bundle on macOS can leave the old
# Mach-O mapped and the new files half-written. The install lane refuses to
# quit the app for you. Quit LU yourself after saving.

LU_INSTALL_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

lu_install_error() {
    printf 'install: %s\n' "$*" >&2
}

lu_install_assert_idle() {
    local pids
    # Two names: tauri productName is LU; cargo package is locally-uncensored.
    # `pgrep; pgrep` cannot be used as the if-condition — the last status would
    # hide a running LU when the second name is idle.
    pids="$(
        { /usr/bin/pgrep -x LU || true; /usr/bin/pgrep -x locally-uncensored || true; } \
            | awk 'NF'
    )"
    if [[ -n "$pids" ]]; then
        lu_install_error "LU is running (PID: ${pids//$'\n'/, }). Quit it yourself after saving, then retry. No process was stopped."
        return 1
    fi
}

lu_install_bundle_id() {
    /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist" 2>/dev/null
}

lu_install_verify() {
    local bundle="$1" got expected
    expected="${LU_APP_BUNDLE_ID:-io.libraxis.oh-my-lu}"
    [[ -d "$bundle/Contents/MacOS" ]] || {
        lu_install_error "not an application bundle: $bundle"
        return 1
    }
    got="$(lu_install_bundle_id "$bundle")" || {
        lu_install_error "no CFBundleIdentifier in $bundle"
        return 1
    }
    [[ "$got" == "$expected" ]] || {
        lu_install_error "bundle id '$got' != '$expected' — refusing to install a stranger over LU"
        return 1
    }
}

lu_install_verify_signature() {
    # Ad-hoc / unsigned local builds (signingIdentity=-) still have a signature
    # object; --strict is what we want for Developer ID. Fall back to a warning
    # only when LU_ALLOW_UNSIGNED_INSTALL=1.
    if /usr/bin/codesign --verify --deep --strict "$1" >/dev/null 2>&1; then
        return 0
    fi
    if [[ "${LU_ALLOW_UNSIGNED_INSTALL:-0}" == 1 || "${LU_INSTALL_ALLOW_ADHOC:-0}" == 1 ]]; then
        printf 'install: signature is not strict-valid; unsigned install override is set so continuing\n' >&2
        return 0
    fi
    lu_install_error "codesign --verify --deep --strict failed for $1
       Signed local install: make release-local && make install-built-app
       Unsigned override:    LU_ALLOW_UNSIGNED_INSTALL=1 make install-built-app"
    return 1
}

lu_install_copy() {
    /usr/bin/ditto "$1" "$2"
}

lu_install_move() {
    /bin/mv "$1" "$2"
}

lu_install_rmdir() {
    /bin/rmdir "$@"
}

lu_install_trash() {
    /usr/bin/trash "$@"
}

lu_install_compare() {
    /usr/bin/diff -qr "$1" "$2"
}

lu_install_receipt() {
    local bundle="$1" key
    printf 'installed_bundle: %s\n' "$bundle"
    for key in CFBundleIdentifier CFBundleShortVersionString CFBundleVersion; do
        printf '%s: ' "$key"
        /usr/libexec/PlistBuddy -c "Print :$key" "$bundle/Contents/Info.plist" || return 1
    done
}

lu_install_trash_generated() {
    local path="$1" phase="$2"
    [[ -e "$path" ]] || return 0
    if lu_install_trash "$path"; then
        return 0
    fi
    lu_install_error "$phase; preserved recovery location: $path"
    return 1
}

lu_install_rollback() {
    local destination="$1" capsule="$2" previous candidate failed
    previous="$capsule/previous/${LU_APP_PRODUCT_NAME:-LU}.app"
    candidate="$capsule/${LU_APP_PRODUCT_NAME:-LU}.app"
    failed="$capsule/Failed-${LU_APP_PRODUCT_NAME:-LU}.app"

    lu_install_assert_idle || {
        lu_install_error "rollback skipped because LU is no longer idle; preserved recovery location: $capsule"
        return 1
    }

    # Do not trust a Bash flag here. A signal may arrive after either mv and
    # before its following assignment; the filesystem is the transaction log.
    if [[ -d "$previous" ]]; then
        if [[ -e "$destination" ]] && ! lu_install_move "$destination" "$failed"; then
            lu_install_error "rollback could not preserve the failed candidate; preserved recovery location: $capsule"
            return 1
        fi
        if ! lu_install_move "$previous" "$destination"; then
            lu_install_error "rollback could not restore the previous bundle; preserved recovery location: $previous"
            return 1
        fi
        if ! lu_install_verify "$destination"; then
            lu_install_error "restored bundle failed identity verification; preserved recovery location: $destination"
            return 1
        fi
        return 0
    fi

    # If the staged candidate is still in the capsule, promotion never began:
    # destination is the original user bundle (or remains absent on a new
    # install). Never infer from a missing `previous` that destination is safe
    # to remove — a failed old-bundle move and a pre-move signal share it.
    [[ -d "$candidate" ]] && return 0

    # Initial-install failure has no user bundle to restore only after the
    # staged candidate has left the capsule. It is then safe to preserve that
    # transaction-owned candidate for Trash.
    if [[ -e "$destination" ]] && ! lu_install_move "$destination" "$failed"; then
        lu_install_error "rollback could not preserve the failed candidate; preserved recovery location: $destination"
        return 1
    fi
}

lu_install_finish_verified_cleanup() {
    local capsule="$1" previous
    previous="$capsule/previous/${LU_APP_PRODUCT_NAME:-LU}.app"
    if [[ -d "$previous" ]] && ! lu_install_trash "$previous"; then
        lu_install_error "installed bundle was verified, but previous bundle could not be sent to Trash; preserved recovery location: $previous"
        return 1
    fi
    if [[ -d "$capsule/previous" ]] && ! /bin/rmdir "$capsule/previous"; then
        lu_install_error "installed bundle was verified, but empty transaction directory remains: $capsule/previous"
        return 1
    fi
    if [[ -d "$capsule" ]] && ! lu_install_rmdir "$capsule"; then
        lu_install_error "installed bundle was verified, but empty transaction capsule remains: $capsule"
        return 1
    fi
}

lu_install_built_app() (
    local source_bundle="$1" destination="$2" parent capsule=""
    local swap_started=false destination_verified=false cleanup_failed=false
    local lock_owned=false
    parent="$(dirname "$destination")"
    [[ "$destination" == "$parent/${LU_APP_PRODUCT_NAME:-LU}.app" && -d "$parent" && ! -L "$parent" \
        && ! -L "$destination" && ! -L "$source_bundle" && -d "$source_bundle" \
        && "$source_bundle" != "$destination" ]] || {
        lu_install_error "source/destination must be distinct physical app directories named ${LU_APP_PRODUCT_NAME:-LU}.app"
        return 1
    }
    [[ ! -e "$destination" || -d "$destination" ]] || {
        lu_install_error "destination is not an application directory"
        return 1
    }
    local lock_directory="$parent/.lu-install-lock"
    lu_install_finish() {
        local exit_status="$1" final_status
        # Keep the EXIT trap disarmed but ignore interrupt signals while this
        # critical section moves recovery data and releases our lock. Ignored
        # dispositions are inherited by child commands such as mv and rmdir.
        trap '' INT TERM
        trap - EXIT
        if [[ -n "$capsule" && -d "$capsule" ]]; then
            if [[ "$destination_verified" == true ]]; then
                lu_install_finish_verified_cleanup "$capsule" || cleanup_failed=true
            elif [[ "$swap_started" == true ]]; then
                if lu_install_rollback "$destination" "$capsule"; then
                    lu_install_trash_generated "$capsule" \
                        "rollback restored the previous bundle but could not send generated leftovers to Trash" \
                        || cleanup_failed=true
                else
                    cleanup_failed=true
                fi
            else
                lu_install_trash_generated "$capsule" \
                    "transaction stopped before swap and could not send generated leftovers to Trash" \
                    || cleanup_failed=true
            fi
        fi
        if [[ "$lock_owned" == true ]] && ! lu_install_rmdir "$lock_directory" 2>/dev/null; then
            lu_install_error "could not release install lock: $lock_directory"
            cleanup_failed=true
        fi
        final_status="$exit_status"
        if [[ "$cleanup_failed" == true && "$final_status" == 0 ]]; then
            final_status=1
        fi
        if [[ "$final_status" == 0 && "$destination_verified" == true ]]; then
            printf 'install: verified; ready for an intentional production-profile launch\n'
        fi
        # Bash preserves the status from before an EXIT trap when the trap body
        # merely returns. Exit explicitly so a finalizer failure is observable.
        exit "$final_status"
    }
    trap 'lu_install_finish "$?"' EXIT

    # Do not leave an owned mkdir lock in the narrow window before its EXIT
    # handler is active. SIGKILL/power loss still cannot be handled; that lock
    # deliberately remains fail-closed for manual inspection and recovery.
    trap '' INT TERM
    /bin/mkdir "$lock_directory" 2>/dev/null || {
        trap 'exit 130' INT
        trap 'exit 143' TERM
        lu_install_error "install lock exists at $lock_directory; no bundle was changed. If this follows SIGKILL or power loss, first verify no installer owns it, inspect $parent/.lu-install.*/previous/${LU_APP_PRODUCT_NAME:-LU}.app for recovery, then remove only an empty lock manually."
        return 1
    }
    lock_owned=true
    trap 'exit 130' INT
    trap 'exit 143' TERM
    lu_install_assert_idle || return 1
    lu_install_verify "$source_bundle" || return 1
    if [[ -d "$destination" ]]; then
        lu_install_verify "$destination" || return 1
    fi
    capsule="$(/usr/bin/mktemp -d "$parent/.lu-install.XXXXXX")" || return 1
    printf 'install_transaction: %s\n' "$capsule"
    lu_install_copy "$source_bundle" "$capsule/${LU_APP_PRODUCT_NAME:-LU}.app" || return 1
    lu_install_verify "$capsule/${LU_APP_PRODUCT_NAME:-LU}.app" || return 1
    lu_install_compare "$source_bundle" "$capsule/${LU_APP_PRODUCT_NAME:-LU}.app" || return 1
    lu_install_assert_idle || return 1
    if [[ -e "$destination" ]]; then
        /bin/mkdir "$capsule/previous" || return 1
        # Arm rollback before moving the user bundle. The trap checks the
        # actual previous path, so it also covers a signal immediately after mv.
        swap_started=true
        lu_install_move "$destination" "$capsule/previous/${LU_APP_PRODUCT_NAME:-LU}.app" || return 1
    else
        swap_started=true
    fi
    if ! lu_install_move "$capsule/${LU_APP_PRODUCT_NAME:-LU}.app" "$destination"; then
        return 1
    fi
    if ! lu_install_verify_signature "$destination" \
        || ! lu_install_compare "$source_bundle" "$destination"; then
        lu_install_error "installed verification failed; rolling back immediately"
        return 1
    fi
    # The destination is now the validated install. Receipt and cleanup errors
    # must never roll it back or remove it.
    destination_verified=true
    if ! lu_install_receipt "$destination"; then
        lu_install_error "installed bundle was verified, but receipt output failed; keeping $destination"
        cleanup_failed=true
    fi
    [[ "$cleanup_failed" == false ]] || return 1
    return 0
)

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    set -euo pipefail
    # shellcheck source=scripts/lib/macos-app.sh
    source "$LU_INSTALL_SCRIPT_DIR/lib/macos-app.sh"
    macos_require_macos
    if [[ "${1:-}" == --check-idle && $# == 1 ]]; then
        lu_install_assert_idle
        exit $?
    fi
    [[ $# -le 1 ]] || { lu_install_error 'usage: install-built-app.sh [source.app]'; exit 2; }
    default_source=""
    if default_source="$(macos_app_bundle 2>/dev/null)"; then
        true
    else
        default_source="$MACOS_REPO_ROOT/release/macos/${LU_APP_PRODUCT_NAME}.app"
    fi
    lu_install_built_app \
        "${1:-$default_source}" \
        "${LU_INSTALL_DEST:-/Applications/${LU_APP_PRODUCT_NAME}.app}"
fi
