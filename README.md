# mdns-find

macOS 局域网服务导航。打开 MdnsFind.app，在菜单栏选择“打开局域网服务”，或直接访问本机 http://localhost/ 和 https://localhost/ 。网络中的其他设备可使用服务器的 .local 名称或 IP。80 和 443 都必须可用。免登录页面展示服务地址及 TXT 信息，适合可信网络。

首次启动时在 macOS 允许本地网络访问。如果页面能打开但服务为空，请检查“系统设置 → 隐私与安全性 → 本地网络”中的 MdnsFind，以及设备是否处于可互通组播的同一链路。授权后如列表仍为空可从菜单栏退出再启动。页面自动重连。点击行展开详情，已确认网页协议的服务旁边显示“打开”。

## 证书

将应用放在可写目录。首次运行在应用旁的 config/generated/ 生成自签名证书。浏览器可能提示不受信任。换用自己的证书时，把 PEM 证书链（叶证书在前）放入 config/cert.pem，配套未加密私钥放入 config/key.pem，限制私钥仅当前用户可读写，重启生效。两者都移走后恢复自动模式。自签名证书在重启时检查地址与有效期。分发应用时不要打包 config/。

## 构建与运行

需要 Rust、Node.js、pnpm，构建脚本会检查前端类型并内嵌页面。应用运行时不需要 Node.js。打包需要 cargo-bundle。

```sh
cargo test
cargo build --release
cargo bundle --release --format osx --binary-path target/release/MdnsFind
codesign --force --sign - target/release/bundle/osx/MdnsFind.app
```

无界面运行使用 `target/release/MdnsFind service run`，配置目录位于独立程序旁。不要和菜单栏实例同时运行。
