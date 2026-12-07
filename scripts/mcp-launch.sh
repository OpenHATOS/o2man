#!/bin/sh
# Starts o2man-mcp for the Claude Code plugin.
#
# Credentials, first match wins:
#   1. plugin options (O2MAN_* below, set from the plugin's userConfig)
#   2. OPENOBSERVE_* already in the environment
#   3. a sops-encrypted env file (O2MAN_SOPS_FILE, default ~/secrets/secrets.env)
#
# Stdout belongs to the MCP protocol: every message here goes to stderr.

# An option that was never set may arrive empty or as its literal placeholder.
opt() {
    case "$1" in
        '' | '${'*) return 1 ;;
        *) printf '%s' "$1" ;;
    esac
}

if ! command -v o2man-mcp >/dev/null 2>&1; then
    echo "o2man-mcp is not on PATH. Install it with:" >&2
    echo "  cargo install --git https://github.com/OpenHATOS/o2man o2man-mcp" >&2
    exit 1
fi

if value=$(opt "$O2MAN_URL"); then export OPENOBSERVE_URL="$value"; fi
if value=$(opt "$O2MAN_EMAIL"); then export OPENOBSERVE_ROOT_EMAIL="$value"; fi
if value=$(opt "$O2MAN_PASSWORD"); then export OPENOBSERVE_ROOT_PASSWORD="$value"; fi
if value=$(opt "$O2MAN_ORG"); then export OPENOBSERVE_ORG="$value"; fi
unset O2MAN_URL O2MAN_EMAIL O2MAN_PASSWORD O2MAN_ORG value

if [ -n "$OPENOBSERVE_URL" ] && [ -n "$OPENOBSERVE_ROOT_EMAIL" ] && [ -n "$OPENOBSERVE_ROOT_PASSWORD" ]; then
    exec o2man-mcp
fi

sops_file=$(opt "$O2MAN_SOPS_FILE") || sops_file="$HOME/secrets/secrets.env"
if [ -f "$sops_file" ] && command -v sops >/dev/null 2>&1; then
    exec sops exec-env "$sops_file" o2man-mcp
fi

echo "o2man: no OpenObserve credentials. Set them with:" >&2
echo "  claude plugin configure o2man@openhatos" >&2
echo "or export OPENOBSERVE_URL, OPENOBSERVE_ROOT_EMAIL and OPENOBSERVE_ROOT_PASSWORD," >&2
echo "or keep them in a sops file at ~/secrets/secrets.env." >&2
exit 1
