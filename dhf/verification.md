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

## UI-001 通用网页入口识别（已确认并部署）

- 4 项 Rust 测试、Clippy 严格检查、发布构建、签名和传输校验通过。覆盖标准类型优先、TXT 协议、自定义 HTTPS 主机名、仅路径兼容、未知协议、恶意路径和非网页服务。
- Mac mini 的 HTTP 和 HTTPS 首页均返回 200。地址已变化，启动时自动更新自签名证书，已用新公开证书校验主机名和局域网 IP。旧应用和配置保存在目标机部署备份目录。
- DNS-001 实时连接收到新类型 _mdnsfindtest._tcp 的 HTTPS 链接，临时公告撤销后消失，最终 9 项。测试期间还观察到列表短暂清空后重新发现。
- 浏览器确认三个“打开”入口均显示，EthercatMaster 工作台、Vault 物料页跳转通过。LabelPrinter 跳转未通过。公告未包含可用的局域网 IPv4，客户端解析别名超时，后续收到的链路本地 IPv4 也无法访问。通过 Mac mini 局域网 IPv4 直接访问同端口返回 200。未修改地址选择或其他应用。

## 零配置 HTTP 代理与帮助页

- PRX-001、PRX-002：本机和 Mac mini 各启动两个临时 HTTP 回显实例，使用独立 mDNS 域名和动态端口。浏览器经列表打开示例，地址栏仅有主机名。撤销并换端口后恢复 200。结束后撤销测试公告并复查。
- PRX-004：同时请求两个应用，确认 POST 内容、查询编码、Host 和 Origin 保持，Forwarded 和 X-Real-IP 被移除。模拟后端故意断开，仅收到一次请求，代理返回 502。
- PRX-005：模拟 /ws 返回 101，文本、二进制和后续文本连续回显。正常关闭及客户端直接断开 TCP 后均观察到后端连接关闭。单元测试覆盖反向断连。
- PRX-006、PRX-007：端口归属、重复 Host、非本机、回环、自身端口与不同 PID 的单元测试通过。实测未知域名 421，同名冲突和离线 503，另一个应用仍返回 200。
- UI-001、UI-002、WEB-001、TLS-001：浏览器检查详情、帮助页和导航，无控制台错误。自身首页及帮助页 HTTP、HTTPS 都返回 200，示例域名 /help 由示例后端响应。Mac mini 发布包、签名及证书指纹核对通过，使用系统图形应用入口启动并保留旧版备份。
- 10 项 Rust 测试、Clippy 严格检查、前端类型检查及发布构建通过。未复测 Finder 双击和快捷方式，未测试长时间负载和物理断网。真实工作台保留 Host 后返回 403，未验证其 WebSocket 与实时数据。另两个仅提供 path 的应用保留直连。未执行设备操作，未修改其他应用。
