# Hopxy

Hopxy 是一个桌面网络调试工作台，结合 HTTP、HTTPS、WebSocket 抓包和 API 请求调试。客户端使用 Tauri、React 和 Rust，浏览器演示版使用同一套界面与模拟数据。

## 本地开发

需要 Node.js 20.19+ 和由 `rust-toolchain.toml` 固定的 Rust 1.95.0。

| 平台 | 构建依赖 |
| --- | --- |
| macOS 13.3+ | Xcode Command Line Tools |
| Windows | Visual Studio C++ Build Tools、Microsoft Edge WebView2 |
| Ubuntu 24.04 | WebKitGTK 4.1、AppIndicator、librsvg、libxdo、OpenSSL 和 C/C++ 构建工具 |

Ubuntu 24.04 可用下面的命令安装依赖。 [Tauri 平台依赖说明](https://v2.tauri.app/start/prerequisites/)

```bash
sudo apt-get update
sudo apt-get install -y libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libxdo-dev libssl-dev build-essential
```

```bash
npm ci
npm run tauri -- dev
```

本机 Release 构建使用 `npm run tauri -- build -- --locked`。在 macOS 上构建同时支持 Intel 和 Apple Silicon 的 DMG，可以运行下面的命令。

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
CI=true APPLE_SIGNING_IDENTITY=- npm run tauri -- build --target universal-apple-darwin --bundles dmg -- --locked
```

## 版本发布

[桌面构建工作流](.github/workflows/desktop.yml)会在普通分支推送和 Pull Request 时运行 Rust 测试并构建前端。推送符合 `vX.Y.Z` 的 Tag 后，工作流默认构建全部桌面安装包。注解 Tag 可以通过 `Packages: macos`、`Packages: windows` 或 `Packages: linux` 选择单个平台。

| 平台 | 安装包 |
| --- | --- |
| macOS 通用版（Intel 和 Apple Silicon） | `.dmg` |
| Windows x64 | NSIS `.exe` |
| Ubuntu 24.04 x64 | `.deb` |

1. 将 `src-tauri/tauri.conf.json` 和 `src-tauri/Cargo.toml` 的版本改成同一个值，然后运行 `cargo update --workspace --manifest-path src-tauri/Cargo.toml` 更新锁文件。HAR 导出版本维护在 `src/captureActions.js`。
2. 提交版本变更和工作流后创建并推送 Tag。以下示例只构建 macOS 通用安装包。

   ```bash
   git tag -a v0.2.3 -m "Hopxy 0.2.3" -m "Packages: macos"
   git push origin v0.2.3
   ```

3. 选中的平台构建成功后，工作流会自动发布到 GitHub Releases。已有同名 Release 时，工作流先上传并校验新安装包，再移除该版本的旧安装包。手动运行工作流时，`platform` 可以选择全部或单个平台，安装包会保存在该次运行的 Artifacts 中。 [GitHub Actions 工作流语法](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax) · [GitHub Release 说明](https://cli.github.com/manual/gh_release_create)

默认的 macOS 构建使用 ad hoc 签名。公开分发时需配置 Apple Developer ID 签名和公证。 [Tauri macOS 签名说明](https://v2.tauri.app/distribute/sign/macos/)

## 捕获、重放和证书

1. Hopxy 启动时自动监听 `0.0.0.0:8888`，接受能够连到该监听地址和端口的客户端，并读取 macOS 当前系统代理状态。需要让本机浏览器通过 Hopxy 时，点击标题栏中央的状态区，选择「接管系统代理」，并按系统提示授权。可在同一处选择「恢复系统代理」。暂停或正常关闭 Hopxy 时，也会恢复接管前的设置。
2. 在「抓包」选择请求，查看响应，然后点击「编辑并重放」。修改地址、方法或正文后点击「发送」，由桌面客户端发出请求。
3. 抓包列表默认显示经过代理的 HTTP 请求和 HTTPS 连接。查看 HTTPS 正文时，先安装并信任 Hopxy 根证书，再从连接详情启用该主机的 HTTPS 解密，或在「工具 → SSL 代理列表」填写测试主机。重新发起请求后即可查看正文。在 macOS 上若授权提示无法弹出，可点「在钥匙串中打开证书」，在「系统」钥匙串里设置 Hopxy 根证书的 SSL 信任。
4. 在「证书」菜单选择 iOS 或 Android，生成临时局域网下载地址。同一网络下，手机可扫描二维码下载 iOS 描述文件或 Android 根证书。分享 10 分钟后自动结束，也可随时关闭分享。系统菜单的「证书 → 导出根证书」可保存本机公开证书。私钥留在 Hopxy 的应用数据目录。[Apple 安装描述文件](https://support.apple.com/zh-cn/102400) [Apple 信任根证书](https://support.apple.com/zh-cn/102390) [Android 应用证书信任](https://developer.android.com/privacy-and-security/security-config)
5. 在「工具」里切换「停用缓存」，控制代理可读取的 HTTP 和 HTTPS 头部。右下角每秒更新经过代理的上传和下载速率。

「工具」菜单中可以设置代理断点、本地与远程映射、允许与阻止列表、网络状况、Protobuf、反向代理和 DNS 映射。工具规则支持精确匹配或用 `*` 匹配域名、路径和完整 URL。弱网可配置延迟、每条请求的上传与下载限速，以及请求失败率。反向代理使用独立的本机回环地址。

在「工具 → 代理设置 → 外部代理设置…」可分别配置 HTTP、HTTPS 和 SOCKS5。HTTP 和 HTTPS 按目标协议匹配，SOCKS5 用于未配置对应网页代理的流量。macOS 可启用 PAC 自动代理配置，启用后优先使用 PAC 的路由结果。包含列表留空时，所有目标都可使用已启用的代理。绕过列表优先，默认直连本机回环地址。列表支持主机名、IP、端口和通配符。代理密码只保留在本次运行的内存中。

「自定义预览标签」「自定义列」和「自定义工具栏」控制工作区显示。「导入／导出设置」使用 Hopxy 的 JSON 配置格式。Java VM 证书安装使用 JDK keytool，macOS 和 Linux 的 Firefox 配置文件安装需要 NSS certutil。「添加自定义证书」接受 PEM 根证书及对应私钥文件。

抓包记录和正文可在当前会话内查看与导出。侧边栏里的规则作用于 API 测试台，系统「工具」菜单里的断点和映射作用于经过代理的请求。

## MCP 服务

在桌面版打开「工具 → MCP 服务…」，选择本机端口（默认 `8765`）并点击「启动服务」。在同一台电脑的 MCP 客户端选择 Streamable HTTP，填入弹窗里的服务地址 `http://127.0.0.1:8765/mcp`，并添加 `Authorization: Bearer <访问令牌>` 请求头。请让客户端直连本机地址。首次使用时服务关闭。启用后，Hopxy 会记住端口并在下次打开时自动启动 MCP。点击「停止服务」可取消自动启动。服务每次启动都会生成新的令牌。

`list_captures` 按完成时间倒序查询当前会话最近 500 条抓包摘要。可按 `host`（域名或 IP，不含端口）和 `status`（HTTP 状态码）筛选，`limit` 默认 25，最多 100。删除或清空抓包会同步更新查询结果。 [Streamable HTTP 规范](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http)

`get_capture` 按摘要中的 `id` 读取完整 URL、请求和响应标头、耗时、正文预览和已解析的数据。`read_capture_body` 按 `id` 和 `section`（`request` 或 `response`）读取已保存的正文。首次从 `offset: 0` 开始，直到 `next` 等于 `total`。`binary` 为 `true` 时，`data` 是 Base64。HTTPS 的标头和正文需要先启用该主机的解密。

### 本地 Mock 和发起请求

| MCP 工具 | 用法 |
| --- | --- |
| `upsert_mock` | 按 `method` 和 `path` 创建或替换响应。可设置 `status`、`contentType` 和 `body`。 |
| `list_mocks` / `delete_mock` | 查看当前会话的 Mock 地址和规则，或按 `method`、`path` 删除规则。 |
| `configure_mock` | 按 `method` 和 `path` 设置 `enabled`（启停规则）或 `responseBreakpoint`（启停响应断点）。 |
| `list_mock_breakpoints` / `continue_mock_response` | 查看本地 Mock 中已暂停的响应，并按 `id` 原样放行。断点超过 30 秒会自动放行，停用规则、停用断点或删除规则也会放行已等待的响应。 |
| `upsert_mock_proxy_rule` | 为经过 Hopxy 主代理的本地 Mock 创建规则。提供原始 `method`、`path`，可用 `mockPath` 指定同一方法下另一条 Mock 响应，并通过 `responseBreakpoint` 启用代理响应断点。 |
| `list_mock_proxy_rules` | 查看当前 MCP 会话创建的代理规则。 |
| `set_mock_proxy_rule_enabled` / `delete_mock_proxy_rule` | 按 `method`、`path` 和 `enabled` 启停规则，或按 `method`、`path` 删除规则。 |
| `send_mock_request` | 按 `method` 和 `path` 实际请求 Hopxy 的本地 Mock，返回状态码、内容类型、正文和耗时。 |
| `prepare_request` | 提供 `method` 和完整的 HTTP 或 HTTPS `url`，可选填 `headers` 对象及 `body` 文本。Hopxy 会打开请求草稿，检查后点击「发送」即可发起真实请求。 |
| `prepare_request_mapping` | 提供原请求的 `method` 和完整 `url`，打开精确匹配的本地映射草稿。可用 `mockPath` 复制同一方法下已有 Mock 的响应，检查并保存后启用映射。 |
| `prepare_response_breakpoint` | 提供原请求的完整 `url`，打开「响应」阶段的断点草稿。检查并保存后，命中的响应会在 Hopxy 中暂停。 |
| `list_response_breakpoints` / `continue_response_breakpoint` | 查看已命中 Hopxy 代理断点的响应，并按 `id` 原样放行。 |

例如，用 `upsert_mock` 创建 `GET /api/items`，设 `contentType` 为 `application/json`，把 `body` 填成 `{"items":[]}` 这段文本。随后用 `send_mock_request` 请求同一路径，或从本机用 `upsert_mock` 返回的 `url` 和 `authorization` 值发出 HTTP 请求。直接请求时把 `authorization` 填入 `Authorization` 请求头。Mock 使用独立的本机临时端口和令牌，停止 MCP 服务后当前规则随会话结束。

用 `configure_mock` 启用响应断点后，可以并行调用 `send_mock_request` 和 `list_mock_breakpoints`，再用 `continue_mock_response` 放行并读取结果。

通过 Hopxy 主代理请求同一会话的 Mock 地址时，会匹配该会话的 Mock 代理规则。请求沿用 Mock 的访问令牌。开启抓包后，命中的代理响应断点通过 `list_response_breakpoints` 和 `continue_response_breakpoint` 查看及放行。停用或删除代理规则后，新请求会继续匹配原来的 Mock。停止 MCP 服务时，这类代理规则随会话结束。

## 源码管理

依赖目录、构建产物、抓包导出、本机根证书状态和签名密钥见 [`.gitignore`](.gitignore)。提交 `package-lock.json`、`src-tauri/Cargo.lock`、Tauri 配置和应用图标，以便 CI 构建桌面安装包。可公开的环境变量模板可以命名为 `.env.example`。

## 浏览器演示

```bash
npm run dev
npm run build:standalone
```

浏览器版使用模拟流量、响应、代理和证书。单文件构建输出到 `dist/hopxy.html`，可离线打开。
