#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

wasm-pack build justpdf-wasm --target web --release --scope kihyun1998 -- --locked

cp justpdf-core/cmaps/adobe/LICENSE.md justpdf-wasm/pkg/LICENSE-ADOBE-CMAPS.md
cp justpdf-render/fonts/urw/OFL.txt justpdf-wasm/pkg/LICENSE-URW-FONTS.txt

cd justpdf-wasm/pkg
npm pkg set 'files[]=LICENSE-*'
