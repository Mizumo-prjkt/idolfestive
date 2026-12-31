#!/usr/bin/env bash
set -euo pipefail

# Termux + Termux:API launcher for idolfestive (non-systemd foreground runner).
# Keeps the server alive while playing SIFAS on the same Android phone by acquiring
# a Termux wake lock and showing a persistent notification with quick controls.
#
# Usage:
#   ./scripts/termux-idolfestive.sh start   [--workspace DIR] [--bind 127.0.0.1:8080] [--region en|jp|all]
#   ./scripts/termux-idolfestive.sh stop    [--workspace DIR]
#   ./scripts/termux-idolfestive.sh status  [--workspace DIR]
#   ./scripts/termux-idolfestive.sh logs    [--workspace DIR]
#   ./scripts/termux-idolfestive.sh generate-keys [--workspace DIR]

CMD="${1:-start}"
shift || true

WORKSPACE="${IDOLFESTIVE_WORKSPACE:-${HOME}/idolfestive-workspace}"
BIND_ADDR="${IDOLFESTIVE_BIND:-127.0.0.1:8080}"
REGION_MODE="${IDOLFESTIVE_REGION_MODE:-all}"
BIN="${IDOLFESTIVE_BIN:-$(command -v idolfestive || true)}"
NOTIF_ID="idolfestive-server"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --workspace) WORKSPACE="$2"; shift 2 ;;
        --bind) BIND_ADDR="$2"; shift 2 ;;
        --region) REGION_MODE="$2"; shift 2 ;;
        --bin) BIN="$2"; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 1 ;;
    esac
done

if [[ -z "${BIN}" ]]; then
    if [[ -x "${WORKSPACE}/idolfestive" ]]; then
        BIN="${WORKSPACE}/idolfestive"
    elif [[ -x "./target/release/idolfestive" ]]; then
        BIN="./target/release/idolfestive"
    else
        echo "Error: idolfestive binary not found in PATH or ${WORKSPACE}/idolfestive." >&2
        echo "Set IDOLFESTIVE_BIN=/path/to/idolfestive or build with: cargo build --release -p idolfestive-server" >&2
        exit 1
    fi
fi

has_cmd() { command -v "$1" >/dev/null 2>&1; }

clear_notification() {
    if has_cmd termux-notification-remove; then
        termux-notification-remove "${NOTIF_ID}" >/dev/null 2>&1 || true
    fi
    if has_cmd termux-wake-unlock; then
        termux-wake-unlock >/dev/null 2>&1 || true
    fi
}

show_running_notification() {
    local web_url="http://${BIND_ADDR/0.0.0.0/127.0.0.1}/webui/admin/"
    local script_path
    script_path="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"

    if has_cmd termux-notification; then
        termux-notification \
            --id "${NOTIF_ID}" \
            --title "IdolFestive Running (${REGION_MODE})" \
            --content "Listening on ${BIND_ADDR} | Open Web Admin or tap Stop" \
            --ongoing \
            --priority high \
            --button1 "Web Admin" \
            --button1-action "termux-open-url ${web_url}" \
            --button2 "Stop Server" \
            --button2-action "bash '${script_path}' stop --workspace '${WORKSPACE}'" \
            >/dev/null 2>&1 || true
    fi
}

case "${CMD}" in
    generate-keys)
        mkdir -p "${WORKSPACE}"
        "${BIN}" --workspace-root "${WORKSPACE}" --generate-keys
        ;;
    status)
        "${BIN}" --workspace-root "${WORKSPACE}" --daemon-status
        ;;
    logs)
        "${BIN}" --workspace-root "${WORKSPACE}" --daemon-logs
        ;;
    stop)
        "${BIN}" --workspace-root "${WORKSPACE}" --daemon-stop
        clear_notification
        if has_cmd termux-toast; then
            termux-toast "IdolFestive stopped" >/dev/null 2>&1 || true
        fi
        ;;
    start)
        mkdir -p "${WORKSPACE}"
        if has_cmd termux-wake-lock; then
            termux-wake-lock >/dev/null 2>&1 || true
        fi
        trap 'clear_notification' EXIT INT TERM

        show_running_notification
        if has_cmd termux-toast; then
            termux-toast "Starting IdolFestive on ${BIND_ADDR}..." >/dev/null 2>&1 || true
        fi

        echo "Running idolfestive in Termux foreground mode:"
        echo "  Binary:    ${BIN}"
        echo "  Workspace: ${WORKSPACE}"
        echo "  Bind:      ${BIND_ADDR}"
        echo "  Region:    ${REGION_MODE}"
        echo "  WebUI:     http://${BIND_ADDR/0.0.0.0/127.0.0.1}/webui/admin/"
        echo

        exec "${BIN}" \
            --workspace-root "${WORKSPACE}" \
            --region-mode "${REGION_MODE}" \
            --bind "${BIND_ADDR}"
        ;;
    *)
        echo "Usage: $0 {start|stop|status|logs|generate-keys} [--workspace DIR] [--bind ADDR] [--region all|en|jp]" >&2
        exit 1
        ;;
esac
