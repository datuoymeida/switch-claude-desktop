# AppSwitchClaude

Chuyển nhanh giữa nhiều tài khoản Claude trong ứng dụng **Claude Desktop** (macOS và Windows) mà không phải đăng xuất rồi đăng nhập lại. Viết bằng Rust, giao diện [egui](https://github.com/emilk/egui).

**Tải về:** bản dựng sẵn cho macOS (`.dmg`) và Windows (`.exe`) nằm ở trang [Releases](../../releases/latest).

## Cài trên macOS

Mở file `.dmg` rồi kéo **AppSwitchClaude** thả lên biểu tượng **Applications** ngay trong cửa sổ đó. Nếu kéo thả trượt, Finder không chép gì và cũng không báo gì.

Cách chắc chắn hơn: mở ứng dụng ngay trong file `.dmg`. Khi chưa được cài, ứng dụng hiện thẻ **"Chưa cài vào Applications"**. Bấm **Cài vào Applications** để nó tự chép vào Applications rồi mở lại từ đó; nó cũng thử đẩy ổ đĩa `.dmg` ra.

Đừng dùng lâu dài bản chạy thẳng từ file `.dmg`. macOS chạy nó từ ổ đĩa ảo, hoặc từ một bản tạm nếu file được tải từ Internet. Cả hai đều mất khi đẩy ổ đĩa ra hay khởi động lại máy, và lúc đó ứng dụng trông như đã bị xoá. Danh sách tài khoản đã lưu không nằm trong ứng dụng nên không mất theo.

## Cập nhật

Bấm **Cập nhật ứng dụng** ở cuối cửa sổ. Ứng dụng hỏi GitHub bản phát hành mới nhất. Nếu có bản mới hơn, nó tải file về, đối chiếu với mã SHA-256 mà GitHub công bố cho file đó, đặt bản mới vào chỗ bản đang chạy rồi tự mở lại bằng bản mới. Danh sách tài khoản đã lưu không bị ảnh hưởng.

- **macOS:** tải file `.dmg` và lấy ứng dụng trong đó. Nếu ứng dụng chưa nằm trong Applications thì bản mới được cài vào Applications.
- **Windows:** tải file `.exe` mới và thay file đang chạy ngay tại chỗ của nó.

Nút này có từ bản 0.1.4; bản cũ hơn cần tải bản mới từ trang Releases một lần.

## Cách dùng

1. **Lưu tài khoản đang đăng nhập.** Mở ứng dụng khi Claude Desktop đã đăng nhập. Thẻ trên cùng báo "Tài khoản chưa lưu": đặt tên (ví dụ *Công việc*) rồi bấm **Lưu tài khoản này**.
2. **Thêm tài khoản khác.** Bấm **+ Thêm tài khoản**. Claude khởi động lại ở màn hình đăng nhập; tài khoản cũ đã được lưu và không bị đăng xuất khỏi máy chủ. Đăng nhập tài khoản mới trong Claude, quay lại ứng dụng, đặt tên và lưu.
3. **Chuyển.** Bấm **Chuyển** ở tài khoản muốn dùng. Claude tự thoát, đổi phiên và mở lại bằng tài khoản đó.

> **Đừng bấm "Log out" trong Claude** với tài khoản muốn giữ: thao tác đó huỷ phiên trên máy chủ nên bản đã lưu cũng mất hiệu lực. Muốn đăng nhập tài khoản khác, hãy dùng **+ Thêm tài khoản**.

Nếu lỡ Log out (hoặc phiên bị máy chủ huỷ vì lý do khác), ứng dụng nhận ra và ghi **"Đã bị đăng xuất khỏi Claude"** ở tài khoản đó. Bấm **Đăng nhập lại** ở tài khoản ấy rồi đăng nhập đúng nó trong Claude: ứng dụng nhận ra tài khoản qua mã của Claude, không cần lưu lại, và phiên mới được chụp khi bạn chuyển sang tài khoản khác.

Claude không lưu e-mail ở dạng đọc được trên máy, nên tên tài khoản do bạn tự đặt (đổi được bằng **Đổi tên**). **Xoá** chỉ bỏ bản lưu trên máy, không đụng tới tài khoản Claude.

## Build và chạy

Cần [Rust](https://rustup.rs) (bản stable mới, cài qua rustup).

**macOS**

```sh
cargo run --release              # chạy thử
./scripts/bundle-macos.sh        # tạo AppSwitchClaude.app (chip Apple và Intel) và file .dmg
```

Kết quả là `dist/macos/AppSwitchClaude.dmg`. Trên máy này cũng cài từ file đó như mục [Cài trên macOS](#cài-trên-macos). Bản `.app` dựng ra nằm trong `target/release/bundle.noindex/`, thư mục mà Spotlight bỏ qua, nên danh sách ứng dụng của máy chỉ hiện bản đã cài.

**Windows**, build ngay trên Windows (cần thêm "Build Tools for Visual Studio" với C++ build tools):

```powershell
cargo build --release
.\target\release\app-switch-claude.exe
```

**Windows**, build chéo từ macOS hoặc Linux (cần Docker đang chạy; không cài thêm gì lên máy):

```sh
./scripts/build-windows.sh       # tạo dist/windows/AppSwitchClaude.exe và AppSwitchClaude-probe.exe
```

`AppSwitchClaude-probe.exe` là bản chẩn đoán chỉ đọc (giống `cargo run --example probe`). Trên một máy Windows mới, nên chạy nó trước trong PowerShell để xem ứng dụng nhận ra những gì.

### Mở trên máy khác

Các file trong `dist/` không được ký bằng chứng chỉ nhà phát triển, nên máy khác sẽ hỏi lại ở lần mở đầu tiên:

- **macOS:** mở ứng dụng trong file `.dmg`. Nếu bị chặn, vào System Settings → Privacy & Security → **Open Anyway**, rồi bấm **Cài vào Applications** trong ứng dụng.
- **Windows:** nếu hiện "Windows protected your PC", bấm **More info** → **Run anyway**.

## Cách hoạt động

Claude Desktop là ứng dụng Electron: "đang đăng nhập" nghĩa là thư mục dữ liệu của nó chứa cookie `sessionKey` của claude.ai, web storage, và các khoá `oauth:*` trong `config.json`. Ứng dụng này:

- **Lưu** một tài khoản bằng cách sao chép đúng những mục đó (`Cookies`, `Local Storage`, `Session Storage`, `IndexedDB`, `WebStorage`, các khoá `oauth:*` và `lastKnownAccountUuid`) vào kho riêng.
- **Chuyển** bằng cách: thoát Claude → lưu lại phiên đang dùng (token và cookie thay đổi theo thời gian, bản mới nhất mới chắc chắn dùng được) → chép phiên của tài khoản kia vào → mở Claude.
- Không đụng tới phần dùng chung: cache, extension, cấu hình MCP (`claude_desktop_config.json`), các thiết lập khác trong `config.json`.

Cookie và token **không bao giờ được giải mã**. Chúng vẫn được mã hoá bằng khoá do hệ điều hành giữ (Keychain trên macOS, DPAPI trên Windows), nên bản lưu chỉ dùng được trên chính máy và tài khoản người dùng này. Ứng dụng chỉ kết nối mạng khi bạn bấm **Cập nhật ứng dụng**: nó hỏi GitHub bản mới nhất và tải file về qua công cụ `curl` của hệ điều hành, không gửi dữ liệu nào của bạn.

| | Dữ liệu Claude Desktop | Kho của ứng dụng này |
|---|---|---|
| macOS | `~/Library/Application Support/Claude` | `~/Library/Application Support/AppSwitchClaude` |
| Windows (MSIX) | `%LOCALAPPDATA%\Packages\Claude_…\LocalCache\Roaming\Claude` | `%APPDATA%\AppSwitchClaude` |
| Windows (bản cài cũ) | `%APPDATA%\Claude` | `%APPDATA%\AppSwitchClaude` |

## Giới hạn

- Phiên đăng nhập của Claude có hạn (khoảng 4 tuần). Ứng dụng hiện ngày hết hạn; khi hết, bấm **Chuyển** sang tài khoản đó rồi đăng nhập lại trong Claude là bản lưu được làm mới.
- Mỗi lúc Claude Desktop chỉ dùng một tài khoản; chuyển tài khoản là khởi động lại Claude (vài giây).
- Ứng dụng không hỏi được máy chủ xem một phiên đã lưu còn sống không (nó không hỏi máy chủ của Claude và không giải mã cookie). Nó chỉ biết phiên đã chết khi thấy Claude tự đăng xuất tài khoản đó, hoặc thấy Claude đang đăng nhập một tài khoản khác mà không qua ứng dụng. Một phiên bị huỷ từ nơi khác (ví dụ "đăng xuất mọi thiết bị" trên web) chỉ lộ ra khi chuyển sang: Claude hiện màn hình đăng nhập và ứng dụng báo lại sau vài giây.
- Bản cập nhật không được ký bằng chứng chỉ nhà phát triển. Ứng dụng tin file tải từ trang Releases của repo này qua HTTPS và mã SHA-256 GitHub công bố cho file đó; ai có quyền phát hành trên repo thì phát hành được bản cập nhật.
- Trên Windows không có cách yêu cầu Claude tự thoát khi nó thu về khay hệ thống, nên ứng dụng phải kết thúc tiến trình Claude. Việc đang làm dở trong Claude lúc bấm chuyển có thể mất.
- Nếu Claude Desktop đổi cách lưu phiên ở một bản cập nhật sau này, ứng dụng cần được cập nhật theo.

## Kiểm tra và chẩn đoán

```sh
cargo test                                               # test đơn vị, test luồng, test giao diện
cargo run --example probe                                # in những gì phát hiện được trên máy (chỉ đọc)
cargo test --test real_data -- --ignored --nocapture     # diễn tập trên BẢN SAO dữ liệu Claude thật
```

`probe` và `real_data` chỉ đọc dữ liệu của Claude và không in giá trị bí mật nào. Nên chạy cả hai trên một máy hoặc kiểu cài đặt mới (nhất là Windows) trước khi dùng thật.

Khi Claude đòi đăng nhập sau một lần chuyển, nhật ký của chính Claude cho biết lý do: `~/Library/Logs/Claude/main.log` (macOS) hoặc `%APPDATA%\Claude\logs\main.log` (Windows). Các dòng `[signin]` và `[account]` ghi lại Claude có đọc được cookie không (`sign_in_cookie_present`), ai bấm đăng xuất (`involuntary=1: no` là người dùng tự bấm) và máy chủ có từ chối phiên không (`status 403`).

Hai biến môi trường để thử nghiệm: `APP_SWITCH_CLAUDE_DATA_DIR` (thư mục dữ liệu Claude) và `APP_SWITCH_CLAUDE_STORE_DIR` (kho lưu tài khoản).

Trên Windows, nếu ứng dụng báo "Không mở được cửa sổ ứng dụng" kèm một lỗi WGPU thì nguyên nhân nằm ở trình điều khiển đồ hoạ. Thử đặt biến môi trường `WGPU_BACKEND=vulkan` (hoặc `gl`) rồi mở lại.

## Cấu trúc mã

| Tệp | Nhiệm vụ |
|---|---|
| `src/switcher.rs` | Các thao tác: lưu, chuyển, thêm, đổi tên, xoá |
| `src/session.rs` | Sao chép / khôi phục các mục chứa phiên đăng nhập |
| `src/config_json.rs` | Đọc và vá `config.json` (kể cả file journal của Claude) |
| `src/cookies.rs` | Đọc tên và hạn cookie từ CSDL SQLite của Chromium (không đọc giá trị) |
| `src/claude_app.rs` | Tìm, thoát và mở Claude Desktop |
| `src/paths.rs` | Tìm thư mục dữ liệu trên từng hệ điều hành |
| `src/store.rs` | Danh sách tài khoản đã lưu |
| `src/install.rs` | Nhận ra ứng dụng chạy từ ngoài Applications và tự cài vào đó (macOS) |
| `src/update.rs` | Tìm bản mới trên GitHub, tải, kiểm SHA-256 và thay bản đang chạy |
| `src/ui/` | Cửa sổ (egui) và luồng chạy nền |
| `assets/`, `scripts/make-icon.swift` | Biểu tượng ứng dụng, và script vẽ lại nó khi muốn đổi màu hay chữ |
