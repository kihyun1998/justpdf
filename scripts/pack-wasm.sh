#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

wasm-pack build justpdf-wasm --target web --release --scope kihyun1998 -- --locked

cp justpdf-core/cmaps/adobe/LICENSE.md justpdf-wasm/pkg/LICENSE-ADOBE-CMAPS.md
cp justpdf-core/cmaps/adobe/ucs2/LICENSE.txt justpdf-wasm/pkg/LICENSE-ADOBE-UCS2-CMAPS.txt
cp justpdf-render/fonts/urw/OFL.txt justpdf-wasm/pkg/LICENSE-URW-FONTS.txt

cd justpdf-wasm/pkg
npm pkg set 'files[]=LICENSE-*'
