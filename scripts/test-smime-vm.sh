#!/usr/bin/env bash
# Apple CMS receives through the account's search list. Run in an exclusively
# occupied disposable virtual Mac or a GitHub-hosted macOS runner.
set -euo pipefail
case "$(/usr/sbin/sysctl -n hw.model)" in
    VirtualMac*) ;;
    *) [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]] || {
        echo "Native receive tests require a disposable macOS VM." >&2
        exit 2
    } ;;
esac
umask 077
scratch=$(mktemp -d "${TMPDIR:-/tmp}/moonmail-smime-vm.XXXXXX")
keychain="$scratch/receiver.keychain-db"
previous=()
# security prints one quoted absolute path per line.
security list-keychains -d user > "$scratch/original-list"
while IFS= read -r line; do
    path=${line#*\"}
    previous+=("${path%\"*}")
done < "$scratch/original-list"
cleanup() {
    security list-keychains -d user -s ${previous[@]+"${previous[@]}"} || return 1
    if [[ -e "$keychain" ]]; then security delete-keychain "$keychain" || return 1; fi
    security list-keychains -d user > "$scratch/restored-list" || return 1
    cmp "$scratch/original-list" "$scratch/restored-list" || return 1
    rm -r "$scratch"
}
trap 'status=$?; trap - EXIT; cleanup || exit 1; exit "$status"' EXIT
trap 'exit 1' HUP INT TERM
security create-keychain -p test-only "$keychain"
security unlock-keychain -p test-only "$keychain"
security list-keychains -d user -s "$keychain"
export MOONMAIL_TEST_RECEIVER_KEYCHAIN="$keychain"
if [[ $# == 1 ]]; then
    "$1" --ignored --exact native_decryption_with_disposable_recipient
else
    cargo test --locked -p moonmail-crypto --test smime_exchange -- --ignored --exact native_decryption_with_disposable_recipient
fi
