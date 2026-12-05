# ACT Voice

Ứng dụng Tauri trên Windows và macOS để chuyển kịch bản thành các bản WAV bằng Voice Clone. Kịch bản, nhân vật và bản thu được lưu trong thư mục dự án trên máy. Dịch vụ OmniVoice nhận văn bản, bản chép lời và WAV tham chiếu khi tạo giọng.

## Sử dụng

1. Trên trang **Cài đặt hệ thống → API Key** của RAG Chatbot, bật quyền **Tổng hợp giọng nói OmniVoice** (`audio:speech`) cho cả dự án và khóa. Dán Base URL HTTPS kết thúc bằng `/api/v1` và khóa vào **Kết nối API** của ACT Voice. Bấm **Kiểm tra kết nối** để xem dự án API của khóa, rồi bấm **Lưu cài đặt** để áp dụng. Xem [hợp đồng tích hợp](API-INTEGRATION.md).
2. Tạo project trong một thư mục bạn chọn hoặc mở thư mục chứa `project.sqlite3`.
3. Trong **Kịch bản**, thêm nhân vật từ tệp WAV PCM, MP3, M4A (AAC hoặc ALAC) hay FLAC tối đa 5 MiB và 15 giây. Nên dùng đoạn nói rõ 3–10 giây mà bạn có quyền sử dụng, cùng bản chép lời khớp với giọng mẫu.
4. Dùng **Thêm đoạn** để chia kịch bản và gán nhân vật cho từng đoạn, hoặc chọn giọng mặc định. Mỗi đoạn được gửi tối đa 2.000 ký tự.
5. Chọn **Tạo giọng** trên từng đoạn hoặc **Tạo giọng hàng loạt**. Theo dõi trạng thái, thử lại yêu cầu lỗi và nghe hoặc chọn bản thu trong lịch sử. Mỗi lần thành công lưu một WAV riêng.
6. Trong **Chi tiết đoạn**, chèn thẻ biểu cảm, chèn khoảng nghỉ hoặc bọc phần văn bản đang chọn bằng thẻ nhịp đọc. Dùng **Nghe** để kiểm tra bản thu. App tự lưu kịch bản và ghi WAV vào thư mục `versions`, với tên như `Đoạn 1 - Trích lời đọc - mã.wav`. Số trong tên theo thứ tự đoạn trong dự án. Dùng **Xoá** trên đoạn để xoá cả đoạn hoặc dùng **Xoá** trong lịch sử để xoá riêng một bản thu.
7. Dùng **Xuất audio** để gộp các bản thu đang dùng thành một tệp WAV theo thứ tự đoạn. Dùng **Xoá lịch sử bản thu** trên thanh công cụ để xoá toàn bộ bản thu đã hoàn thành của dự án và giữ lại kịch bản. Mục **Tiến độ tạo giọng** hiển thị tối đa 10 yêu cầu mỗi trang.

**Cấu hình Voice Clone** điều khiển ngôn ngữ, cách đọc và tham số suy luận khi endpoint trả `clone_options: true` trong health check. Chọn cách đọc có sẵn, ví dụ thì thầm hoặc cao độ thấp. Worker của repo nhận tùy chọn dưới dạng trường multipart `generation_settings` chứa JSON. Gateway tương thích chuyển cùng đối tượng từ payload JSON của `/audio/generations` sang worker. Các gateway cũ có thể tiếp tục dùng cấu hình mặc định. Bản thu của dự án cũ có thể nghe từ lịch sử.

Worker xử lý `[pause]`, `[pause 500ms]`, `[pause 1s]`, `[slow]…[/slow]`, `[fast]…[/fast]`, `[emphasis]…[/emphasis]` và `[spell]…[/spell]` trong văn bản. Gateway chuyển nguyên văn và trả `speech_tags: true` trong health check khi worker đã hỗ trợ. Các thẻ nghỉ, tốc độ và nhấn mạnh chạy với thời lượng tự động. Nhấn mạnh giảm tốc xuống 0,92× và tăng nhẹ âm lượng của phần được đánh dấu.

Khóa API được lưu trong Windows Credential Manager hoặc macOS Keychain. Nếu đổi kết nối giữa chừng, hãy dùng lại địa chỉ và khóa đã gửi job để tiếp tục theo dõi, hoặc chọn **Dừng theo dõi** để tạo lại đoạn với kết nối hiện tại.

## Bộ cài

Tải bản mới tại [GitHub Releases](https://github.com/ncuong0704/ACT-Voice/releases). Dùng tệp `.exe` trên Windows x64 hoặc tệp `.dmg` trên macOS 13.3 trở lên (Intel và Apple Silicon). Đối chiếu tệp tải về với `SHA256SUMS.txt` của release. Mở lại thư mục dự án cũ có `project.sqlite3` sau khi cài.

Bộ giải mã audio Symphonia 0.6.1 được phân phối theo [MPL 2.0](https://www.mozilla.org/MPL/2.0/). Có thể tải [mã nguồn Symphonia 0.6.1](https://github.com/pdeljanov/Symphonia/archive/ee35874b571a35a9a6e15d3bc9a3aaf8f11fbeee.tar.gz) từ kho của nhà phát triển.

Trên Windows, ACT Voice có thể xuất hiện bên cạnh bản AI Voice Editor cũ. Khi gỡ bản cũ, bỏ chọn **Delete application data** để giữ cấu hình chung.

Khi release chưa có chứng chỉ, Windows có thể hiện cảnh báo SmartScreen. Bản Mac được ký ad hoc và có thể cần mở lần đầu bằng **System Settings → Privacy & Security → Open Anyway** sau khi kiểm tra SHA-256. Sau khi nâng cấp bản ký ad hoc, Keychain có thể yêu cầu cấp lại quyền truy cập khóa API đã lưu. API giọng nói cần được bật trên gateway trước khi dùng URL production.

### Kết nối thử nghiệm trực tiếp với GPU

App hiện có thể tiếp tục đọc các job đã nộp qua địa chỉ loopback khi còn quyền truy cập. Mở đường hầm SSH và dùng địa chỉ `http://127.0.0.1:8787` với mã truy cập nội bộ dành cho môi trường thử nghiệm:

```powershell
ssh -N -L 8787:127.0.0.1:8787 -p 2222 USER@GPU_HOST
```

### Kết quả thử nghiệm ngày 04/12/2026

Đã kiểm tra A30 bằng giọng mẫu tiếng Việt tổng hợp 4,77 giây và đầu ra WAV PCM16 mono 24 kHz. OmniVoice dùng đỉnh 2.756 MiB (2,69 GiB) trong hai lượt đo. GPU 1 còn tối thiểu 5.488 MiB (5,36 GiB) trong bài thử. Bài thử không tạo tải OCR có kiểm soát.

| Văn bản | Thời gian từ lúc gửi đến lúc tải WAV | Thời lượng WAV |
|---|---:|---:|
| 68 ký tự | 2,09 giây | 4,55 giây |
| 1.035 ký tự | 6,39 giây | 66,51 giây |

## Build desktop

Cần Node.js, Rust ổn định với target MSVC, Microsoft C++ Build Tools và WebView2. Xem [điều kiện build Tauri trên Windows](https://v2.tauri.app/start/prerequisites/#windows).

```powershell
cd desktop
npm ci
npm test
npm run build
npm run tauri build -- --bundles nsis
```

Chạy bản dev bằng `npm run tauri dev` trong `desktop`. Tauri đặt installer NSIS trong `desktop/src-tauri/target/release/bundle/nsis`.

Trên macOS, cài Xcode Command Line Tools, Node.js và Rust, rồi chạy trong `desktop`:

```sh
npm ci
rustup target add aarch64-apple-darwin x86_64-apple-darwin
APPLE_SIGNING_IDENTITY=- npm run tauri build -- --target universal-apple-darwin --bundles dmg
```

Tag `v<phiên bản>` chạy GitHub Actions để kiểm thử, đóng gói cả hai bản và phát hành cùng mã SHA-256. Workflow hỗ trợ ký Windows qua `WINDOWS_CERTIFICATE` và `WINDOWS_CERTIFICATE_PASSWORD`, và ký/notarize macOS qua chứng chỉ Developer ID và thông tin tài khoản Apple trong GitHub Secrets.

## GPU API

Runtime dùng `omnivoice==0.2.1`, checkpoint `k2-fsa/OmniVoice` commit `3fc979d1cd72492cd679c5ac2611e0d7ac047ba1` và FP16. Compose dành một worker cho GPU vật lý số 1 và bind cổng 8787 trên loopback. Các file tạm của API hết hạn theo cấu hình. Điều chỉnh vị trí GPU nếu chạy trên một máy khác.

Trên máy Linux có Docker Compose và NVIDIA Container Toolkit, sao chép `api/.env.example` thành `api/.env` và đặt `OMNIVOICE_API_TOKEN` ngẫu nhiên. Dùng token đó để xác thực từ gateway đến worker. Từ thư mục `api` chạy:

```sh
docker compose up -d --build
docker compose logs -f
```

Để thử qua đường hầm, từ Windows dùng:

```powershell
ssh -N -L 8787:127.0.0.1:8787 -p 2222 USER@GPU_HOST
```

Để cấp URL từ xa, chuyển tiếp địa chỉ loopback của dịch vụ qua HTTPS. OpenAPI do FastAPI phục vụ. API tạo job bằng `POST /v1/generations`, đọc trạng thái qua `GET /v1/jobs/{id}` và tải WAV qua `GET /v1/jobs/{id}/result`. Hãy giữ cùng `client_request_id` khi gửi lại cùng yêu cầu.

Checkpoint OmniVoice trong cấu hình này dành cho sử dụng cá nhân, phi thương mại. Mã nguồn OmniVoice và trọng số có giấy phép riêng. Trọng số dùng CC BY-NC và được tải khi worker khởi động. [Điều khoản model](https://huggingface.co/k2-fsa/OmniVoice#license)

### Kết nối riêng từ RAG Chatbot qua WireGuard

Khi hai máy cùng tham gia mạng WireGuard, triển khai thêm `compose.wireguard.yaml`
với địa chỉ WireGuard của máy GPU. Ví dụ trên máy GPU Viettel:

```sh
OMNIVOICE_WIREGUARD_IP=10.10.0.2 docker compose -f compose.yaml -f compose.wireguard.yaml up -d --no-deps api
```

Dịch vụ vẫn nhận kết nối loopback và có thêm cổng trên địa chỉ WireGuard. Cấu hình
`PUBLIC_API_OMNIVOICE_URL=http://10.10.0.2:8787` trên RAG Chatbot, cùng token nội bộ
của worker và khóa ký job giống nhau ở hai slot API. Desktop dùng URL của gateway
và khóa được cấp trong trang API Key. Kiểm tra trước trên preview với project thử nghiệm.

## Kiểm thử API

```powershell
cd api
python -m venv .venv
.venv\Scripts\python -m pip install -r requirements-test.txt
.venv\Scripts\python -m pytest -q
```

Bộ test API dùng adapter giả để kiểm tra job và đầu ra WAV. Kết quả của nó độc lập với benchmark chất lượng tiếng Việt, thời gian tạo giọng và VRAM trên A30.
