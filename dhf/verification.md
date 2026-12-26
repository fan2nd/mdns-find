# 验证记录

需求及架构均在实现前确认。三项 Rust 测试、Clippy 严格检查、前端类型检查、Vite 构建、arm64 发布构建和本地签名检查通过。

| 编号 | 证据和结果 |
|---|---|
| WEB-001 | 分别模拟 80、443 占用，程序指出冲突端口并退出，释放后可启动。无界面、macOS Launch Services 启动通过。Finder 自动化超时，未验证实际双击、快捷方式、菜单退出及控制台是否闪现。 |
| TLS-001 | certificates_and_recovery 验证自动生成与复用、缺少私钥、错配和恢复。Mac mini 生成独立证书，私钥权限 0600。从另一台 Mac 指定该公开证书校验 IP 和 本地 mDNS 主机名，HTTPS 均返回 200。未用外部 CA 实签证书实测。 |
| DNS-001 | 本机无界面运行发现 9 个真实服务。dns-sd 临时公告出现、撤销消失，无需刷新。live_catalog_handles_local_addresses_and_withdrawal 验证同名不同类型、多地址、重复事件、地址变化及撤销。未模拟无撤销的 TTL 过期或物理断网。 |
| UI-001 | 浏览器桌面及 390 × 844 视口检查单列表、展开 Vault 主机名和 TXT、点击打开真实 Vault，控制台无错误。停服后提示重连。navigation_preserves_authority 验证异常路径、HTTPS 和非 Web 类型。 |

## Mac mini 部署（更名前的 ServiceDiscover 版本）

目标为 Mac mini，安装目录 ~/Applications/ServiceDiscover/。传输前后 ZIP SHA-256 一致，应用签名校验通过。使用当前桌面用户启动，未改登录项。另一台 Mac 通过 HTTP 和 HTTPS 均能打开首页。首次检查发现列表为空。用户允许本地网络访问后，原进程仍为空，重启 ServiceDiscover 后恢复。

DNS-001 部署复测通过。Mac mini 的同一条 HTTPS SSE 连接记录到 10 → 11 → 10，临时 ServiceDiscoverCheck 公告注册后自动出现，撤销后自动移除。服务包含本机 Vault、LabelPrinter 及其他局域网设备。另一台 Mac 访问公告解析出的 Vault与 LabelPrinter首页均返回 HTTP 200。

## mdns-find 更名验证

项目名 mdns-find，前端包 mdns-find-web，程序与应用名 MdnsFind。保留原 macOS Bundle ID，未替换 Mac mini 运行实例。cargo fmt --check、3 项单元测试、Clippy 严格检查、前端类型检查、发布构建、应用签名与 ZIP 完整性检查通过。新应用未在 Mac mini 上启动验证。

## Mac mini 更新至 MdnsFind

已切换到 ~/Applications/MdnsFind/MdnsFind.app。原 ~/Applications/ServiceDiscover/ 目录保留备份，原进程已停止。新版 ZIP 传输校验及应用签名验证通过。

- WEB-001、TLS-001：MdnsFind 同时监听 80 和 443，原证书文件 SHA-256 未变。另一台 Mac 通过 本地 mDNS 主机名 的 HTTP、HTTPS 及 局域网 IP 的 HTTPS 均返回 200，HTTPS 使用更新前的公开证书校验。
- DNS-001、UI-001：发现 10 个真实服务。通过同一条 HTTPS SSE 连接验证 MdnsFindCheck 注册及撤销，数量 10 → 11 → 10，无发现错误。按实际公告访问 Vault 和 LabelPrinter 首页，均返回 HTTP 200。测试公告已撤销。
