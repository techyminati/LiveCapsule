// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  server: { port: 5317, strictPort: true },
  // Safari 13 is the webview on macOS 10.15, the oldest system we support.
  build: { target: ["es2020", "safari13"], outDir: "dist", emptyOutDir: true },
});
