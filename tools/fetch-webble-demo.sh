#!/bin/sh
# The unchanged Web Bluetooth demo that web/webble/ runs against the emulated ESP32-S3: the PLAYBULB
# Candle demo of WebBluetoothCG/demos (Apache-2.0), at a pinned commit, each file checked by
# SHA-256, into web/webble/demos/playbulb-candle (not committed). Its code.getmdl.io/ files are
# Material Design Lite v1.0.4 (google/material-design-lite, Apache-2.0, headers kept), as the demo
# repository carries them. The demo's service worker (sw.js) is left out: the site serves none, and a
# copy an older version of this script fetched is removed. docs/web-bluetooth.md has more.
set -e
cd "$(dirname "$0")/.."
C=7b7397df596888b51043586a187a5b2e08f14ecd
D=web/webble/demos/playbulb-candle
mkdir -p "$D/code.getmdl.io/1.0.4"
rm -f "$D/sw.js"
get() { curl -fsSL --retry 5 --retry-all-errors --retry-delay 5 "https://raw.githubusercontent.com/WebBluetoothCG/demos/$C/$1" -o "$2"; }
get LICENSE "$D/LICENSE"
for f in README.md index.html app.js playbulbCandle.js styles.css manifest.json github.png color-wheel.png \
    code.getmdl.io/1.0.4/material.min.js code.getmdl.io/1.0.4/material.green-light_green.min.css; do
  get "playbulb-candle/$f" "$D/$f"
done
cat > "$D/SHA256SUMS" <<SUMS
c6596eb7be8581c18be736c846fb9173b69eccf6ef94c5135893ec56bd92ba08  $D/LICENSE
5c1a564353060fbf683c3e81c9356e70815ecb85c9065d711635d2fefb57a692  $D/README.md
7d84741b2e34543689bf97f2aa079befd8cfb6842d00dc0894b5dcaf14a7a188  $D/index.html
fe606dbc0162250f6efebbf6dca95475f706b340869cc7ac41593d7d3272d231  $D/app.js
c420b715160b8e4b58453be992c9d6dffbf6b3e76fa7761b8d166d54e2d87e42  $D/playbulbCandle.js
a3ceee396a983f7998d41391a73ce9fb89b554289c01e93aef3f6f54b3a502e8  $D/styles.css
be85ae12f7322b20715e61fc18b50d97b972134ee550d210b0a469528b3551ff  $D/manifest.json
6b4582ced3c5b039423243207f470dcba7288918131657f89e9bdcada6fa8a40  $D/github.png
bb861e4f9b335b4f330e6abeec6d65495564993a2582501728a0b209397c5e34  $D/color-wheel.png
48f81f969ef1183b1e1041fd54f412ffac273e8337b9dca09b92a7d3b415f419  $D/code.getmdl.io/1.0.4/material.min.js
d476db6c59696bc20d48875f25c0da37fda2742da80801aadd247cfbc79ac5a8  $D/code.getmdl.io/1.0.4/material.green-light_green.min.css
SUMS
if command -v shasum >/dev/null 2>&1; then shasum -a 256 -c "$D/SHA256SUMS"; else sha256sum -c "$D/SHA256SUMS"; fi
