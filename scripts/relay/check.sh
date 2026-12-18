#!/bin/bash
set -euo pipefail

# macOS also ships LibreSSL, whose s_client lacks -verify_hostname.
if [[ -x /opt/homebrew/opt/openssl@3/bin/openssl ]]; then
    export PATH="/opt/homebrew/opt/openssl@3/bin:$PATH"
fi
if [[ $(openssl version) != OpenSSL\ [34].* ]]; then
    echo "Put OpenSSL 3 or 4 on PATH to verify the server name." >&2
    exit 1
fi

# Bound the whole check, including DNS and the wait for a binary reply.
exec python3 - "$@" <<'PY'
import re
import subprocess
import sys

match = re.fullmatch(r'([a-zA-Z0-9][a-zA-Z0-9.-]*):([1-9][0-9]{0,4})', sys.argv[1]) if len(sys.argv) == 2 else None
if not match or int(match[2]) > 65535 or match[2] == '443':
    sys.exit('Usage: scripts/relay/check.sh <name:port> (use 8443 for Funnel)')
name = match[1]
cmd = ['openssl', 's_client', '-connect', sys.argv[1], '-servername', name,
       '-verify_return_error', '-verify_hostname', name, '-brief', '-ign_eof']

# Protocol 2 postcard Hello, as in moss_sharing::check_server. Empty project,
# secret, person (id, name, colour, status), CHECK_SERVER as LEB128,
# create=false and no key. This public probe can go with the preface.
hello = bytes(16 + 32 + 16 + 3) + b'\xfe' + b'\xff' * 8 + b'\x01\x00\x00'
probe = b'MOSS\0\x02' + len(hello).to_bytes(4, 'big') + hello
try:
    result = subprocess.run(cmd, input=probe, capture_output=True, timeout=15)
except subprocess.TimeoutExpired as error:
    result = error
if b'Verification: OK' not in (result.stderr or b''):
    sys.exit(f'TLS certificate for {name} could not be verified. Check the address, trust chain and Funnel status. Moss not confirmed.')
print(f'TLS certificate valid for {name}.')
reply = result.stdout or b''
# Two length-prefixed frames, Reply::Ready (15) then Reply::Checked (13).
if reply != b'\0\0\0\x01\x0f\0\0\0\x01\x0d':
    sys.exit('No Moss protocol 2 reply. Check the server version, TCP forwarding target and moss-relay.service.')
print('Moss answered the protocol 2 check.')
PY
