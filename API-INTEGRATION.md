# API tài liệu, LLM và OmniVoice

Phần `/api/v1` mô tả gateway RAG Chatbot. Mã gateway, các script `backend/examples/` và các overlay production của gateway thuộc repo RAG Chatbot. Repo ACT Voice chứa ứng dụng desktop, tài liệu này và worker giọng nói trong `api/`.

## Cấu hình bên gọi

Ba trường cấu hình LLM:

| Trường | Giá trị |
| --- | --- |
| Base URL | `https://<domain>/api/v1` |
| Endpoint đầy đủ (nếu ứng dụng yêu cầu) | `https://<domain>/api/v1/chat/completions` |
| Tên mô hình | Mã `id` được cấp trong trang API Key hoặc `GET /models` |
| API Key | Secret được hiển thị một lần lúc tạo key |

Không tự thêm `/chat/completions` vào Base URL nếu thư viện đã thêm đoạn đó. Model phải khớp ID trong registry và được cả project lẫn key cho phép. Key được giữ ở backend của bên tích hợp, gửi qua `Authorization: Bearer <key>`; không đặt vào URL hay JavaScript trình duyệt.

Trong trang **Cài đặt hệ thống → API Key**, tạo dự án, chọn dịch vụ/model và hạn mức, sau đó tạo key. Mặc định key hết hạn sau 90 ngày. Để thay key, tạo key mới, chuyển ứng dụng sang key mới rồi thu hồi key cũ. Không có chức năng xem lại secret.

Ba quyền trên trang **Vai trò & Quyền hạn → Quản lý API** có phạm vi toàn bộ dự án API: xem metadata key, quản lý project/key, xem thống kê. Chỉ ADMIN được cấp mặc định. Quyền quản lý key không cấp quyền sửa vai trò hoặc xem thống kê. Scope dịch vụ gồm `documents:convert`, `chat:complete` và `audio:speech`, độc lập với quyền quản trị của người dùng. Cấp scope tương ứng cho cả dự án và key.

## Tổng hợp giọng nói OmniVoice bằng OpenAI SDK

Khi dịch vụ OmniVoice được bật, dùng cùng Base URL `https://<domain>/api/v1` và
API Key có quyền **Tổng hợp giọng nói OmniVoice** (`audio:speech`) ở cả dự án lẫn
key. Gọi trực tiếp model `omnivoice` với `voice='clone'`. Có thể để trống quyền
mô hình hội thoại khi chỉ dùng OmniVoice.

`POST /api/v1/audio/speech` trả về tệp `audio/wav`. Gửi dữ liệu WAV PCM tham chiếu
dưới dạng Base64 thuần trong `reference_audio`, với kích thước trước khi mã hóa
tối đa 5 MiB và 15 giây. `reference_text` là lời thoại trong mẫu, tối đa 1.000 ký tự. Văn bản
cần tổng hợp (`input`) tối đa 2.000 ký tự. SDK truyền hai trường tham chiếu qua
`extra_body`.

```python
import base64
import os
from pathlib import Path
from openai import OpenAI

with OpenAI(base_url=os.environ['ACT_API_BASE_URL'], api_key=os.environ['ACT_API_KEY'],
            max_retries=0) as client:
    audio = client.audio.speech.create(
        model='omnivoice', voice='clone', input='Đây là đoạn âm thanh được tổng hợp.',
        response_format='wav',
        extra_body={
            'reference_audio': base64.b64encode(Path('giong-mau.wav').read_bytes()).decode('ascii'),
            'reference_text': 'Xin chào, đây là giọng mẫu của tôi.',
        },
    )
    audio.write_to_file('ket-qua.wav')
```

Cài SDK bằng `python -m pip install openai`. Đặt hai biến môi trường nêu trong ví dụ, lưu đoạn Python thành `tao-giong.py` cạnh `giong-mau.wav`, rồi chạy `python tao-giong.py`. Để gửi lại cùng nội dung trong cùng dự án, thêm `extra_headers={'Idempotency-Key': '<UUID>'}` vào lần gọi SDK và giữ nguyên UUID giữa các lần thử.

Trong ACT Voice, dùng cùng Base URL và API Key. Các endpoint dưới
`/api/v1` đều dùng quyền `audio:speech`.

| Endpoint | Kết quả |
| --- | --- |
| `GET /audio/health` | Kiểm tra kết nối và trả `project_id` của khóa đang dùng |
| `POST /audio/generations` | Gửi cùng payload như `/audio/speech` và nhận `202` với `job_id`, `status`, `error` |
| `GET /audio/jobs/{id}` | Xem trạng thái tác vụ bằng `job_id` đã lưu |
| `GET /audio/jobs/{id}/result` | Tải WAV khi tác vụ hoàn tất |

Khi health trả `clone_options: true`, `/audio/generations` có thể nhận đối tượng `generation_settings` trong JSON. `instruct` dùng thuộc tính OmniVoice 0.2.1 như `whisper` hoặc `low pitch`. Khi health trả `speech_tags: true`, gateway chuyển nguyên văn các thẻ điều khiển nhịp đọc tới worker. Worker trực tiếp nhận `generation_settings` dưới dạng chuỗi JSON trong multipart ở `POST /v1/generations`.

Để tiếp tục tác vụ, app dùng key thuộc cùng project đã gửi yêu cầu. Có thể thay
key hết hạn bằng key mới của project đó. Trang API Key ghi nhận trạng thái,
thời gian và dung lượng của yêu cầu tạo giọng nói. Gateway nhận một yêu cầu
`/audio/speech` đồng bộ tại một thời điểm. Nếu nhận `429`, chờ theo `Retry-After`
và gửi lại cùng `Idempotency-Key` nếu đã cấp mã này.

## LLM thuần

```python
import os
from openai import OpenAI

client = OpenAI(base_url=os.environ['ACT_API_BASE_URL'], api_key=os.environ['ACT_API_KEY'])
response = client.chat.completions.create(
    model='ID_DUOC_CAP',
    messages=[
        {'role': 'system', 'content': 'Bạn là chuyên gia phân tích hợp đồng.'},
        {'role': 'user', 'content': 'Phân tích văn bản sau: ...'},
    ],
    max_tokens=2048,
)
print(response.choices[0].message.content)
```

Dùng `stream=True` để đọc delta. Tập con hỗ trợ: messages văn bản với role system/user/assistant, model, stream, temperature khi model hỗ trợ, max_tokens hoặc max_completion_tokens. Một request chỉ dùng một trường giới hạn output; mặc định 2048, trần 32768 token. Input tối đa 200 messages, 256000 byte UTF-8 nội dung; provider còn kiểm tra context window thực tế. Sampling temperature không được hỗ trợ trên nhánh Anthropic hiện tại và sẽ bị từ chối thay vì âm thầm bỏ qua.

Không chạy RAG, tìm tài liệu, gọi AMS hoặc thêm prompt trả lời cố định của web. Không nhận ảnh, tools, arbitrary extra_body/provider URL hoặc secret upstream. Link ảnh trong Markdown không làm model văn bản nhìn được ảnh. Usage thiếu từ provider được trả `null`; không ước lượng rồi coi là số đo thật. Lỗi stream trả sự kiện error, không trả `[DONE]` thành công giả.

## File → Markdown

1. `POST /document-conversions`, multipart chỉ cần trường `file`; trả `202` và `id`.
2. `GET /document-conversions/{id}` tới khi `status=succeeded`.
3. `GET /document-conversions/{id}/download`: `.md` nếu không có ảnh, ZIP nếu có ảnh. Kiểm tra `Content-Type` và `Content-Disposition`.
4. Lưu kết quả về hệ thống của bên gọi. Có thể `DELETE /document-conversions/{id}` để dọn sớm.

Các đường dẫn trên đều dưới `/api/v1`, dùng key có scope `documents:convert`. Có `/result` cho JSON và `/assets/{asset_id}` để tải từng ảnh riêng. API Key cùng project có thể truy cập tác vụ project đó; key project khác nhận 404. Key bị thu hồi không tải được kết quả. Hết hạn kết quả trả 410 dù tác vụ dọn chưa chạy.

`Idempotency-Key` được giữ trong thời gian metadata tồn tại. Gửi lại cùng key và cùng nội dung trả tác vụ cũ; nội dung khác trả 409. Hết hạn không tự chuyển đổi lại: dùng idempotency key mới nếu muốn tạo tác vụ mới.

Trong checkout **RAG Chatbot**, Python helper `backend/examples/public_api_client.py` đóng gói upload/poll/download/xóa sớm. Thiết lập `ACT_API_BASE_URL` và `ACT_API_KEY` rồi chạy:

```powershell
python backend/examples/public_api_client.py hop-dong.pdf ket-qua
```

Hệ thống tự chọn native/OCR và xử lý watermark. Có thể cảnh báo partial/not_identified/failed, không khẳng định đã xóa sạch mọi watermark. Nội dung raster đã bị che không thể luôn khôi phục. Tài liệu gốc không bị sửa. Đọc `warnings` từ trạng thái/kết quả trước khi dùng cho dữ liệu cần độ chính xác cao.

Lớp watermark PDF nhận diện được được loại khỏi bản làm việc. Dấu mờ đã dính vào ảnh scan chỉ được đánh giá khi không xác định chắc: hệ thống giữ nguyên pixel và phát cảnh báo, tránh xóa nhầm nét ký hoặc sơ đồ màu nhạt. Không dùng màu nhạt/hướng chéo làm bằng chứng đủ để xóa nội dung.

Excel xuất theo sheet dưới dạng tên cột/giá trị, giữ ảnh nhúng khi có thể; biểu đồ hoặc đối tượng không trích xuất được có cảnh báo. Không thực thi macro, không tính lại công thức bằng cách chạy Excel. Kết quả có hình dùng đường dẫn tương đối `assets/`; Markdown không tái hiện toàn bộ bố cục trang gốc.

## Lưu trữ và giới hạn

- Kết quả 24 giờ kể từ khi hoàn tất; dọn vật lý mỗi 15 phút. Metadata/audit mặc định 30 ngày, không lưu nội dung prompt/file.
- Đầu vào 25 MiB, tối đa 80 trang PDF mặc định; hạn workspace 256 MiB/job và 2 GiB tổng lưu tạm. Hạn project mặc định 1 GiB, 2 job pending/running.
- Kết quả/processor archive tối đa 96 MiB mỗi loại, Markdown tối đa 1 MiB; ảnh và ô bảng tính có giới hạn kiểm tra trong processor.
- Hạn request mặc định 60/phút, 1000/ngày; tổng concurrency HTTP 4, theo key/project 2. LLM timeout tối đa mặc định 180 giây; conversion queue 1 giờ, worker 30 phút.
- Hạn project/key là phần giao với trần hệ thống. Quota bao gồm input, file trung gian và kết quả; thiếu disk hoặc dịch vụ quota sẽ từ chối nhận thêm.

Đọc mã lỗi trong `error.code` và `X-Request-ID`. Mã thường gặp: 401 key không hợp lệ/hết hạn/thu hồi; 403 thiếu scope/model; 409 idempotency conflict; 410 kết quả hết hạn; 413 quá dung lượng; 429 hết hạn mức; 503 dịch vụ tạm không sẵn sàng. Không retry mù một LLM stream đã phát một phần.

## Vận hành và bật dịch vụ

Public API mặc định tắt (`PUBLIC_API_ENABLED=false`), trang quản trị vẫn dùng được sau migration. File mẫu: `deploy/public-api.env.example`.

Chuẩn bị cùng revision đã kiểm thử cho API, RQ worker, document CPU và GPU inference; giữ PostgreSQL/Redis đang có. Inference image cache giữ trong RAM có hạn byte/số ảnh và TTL mặc định 900 giây (`DOCUMENT_INFERENCE_IMAGE_TTL_SEC`), reaper chạy mỗi 30 giây. Cần cập nhật image inference để có chính sách hết hạn này. Chạy migration bằng entry point hiện tại `python -m api.migrate`. Các bảng public API là bổ sung, không xóa bảng dữ liệu cũ.

Luồng PDF/Word cần document CPU và inference nội bộ, gồm chế độ private không giữ cache tài liệu lâu dài. Đối chiếu overlay `docker-compose.documents-vps.yml`. Dùng thêm `docker-compose.public-api.yml` để API blue/green và mọi RQ worker xử lý tài liệu cùng mount named volume `public_api_results` tại `/var/lib/rag/public-conversions`. Không mount đường dẫn đó vào static `/images` hoặc thư mục tài liệu web.

Overlay đặt CPU private scratch vào tmpfs riêng `/private-api`, trần 2 GiB và uid/gid 10001, gồm cả khoảng trống dự phòng 1 GiB mà bộ ghi ảnh OCR yêu cầu. Nhờ đó một lần ghi từ thư viện ngoài vượt kiểm tra trung gian cũng không làm đầy ổ host. Các máy không dùng overlay cần cấu hình `DOCUMENT_CPU_PRIVATE_DIR` trên filesystem có quota hữu hạn tương đương. Scratch được dọn khi request kết thúc; file mồ côi có lượt thu gom mỗi 15 phút.

Ví dụ kiểm tra cấu hình (không tự khởi động lại dịch vụ):

```text
docker compose --env-file backend/.env -f docker-compose.prod.yml -f docker-compose.documents-vps.yml -f docker-compose.public-api.yml config --quiet
```

Bật `PUBLIC_API_ENABLED=true` sau migration, kiểm tra volume/quota, document CPU private mode, worker revision, model health và HTTPS. Áp dụng vào đúng API/RQ services theo quy trình phát hành hiện tại; không dùng `up` toàn stack để cập nhật tính năng. Cleanup khởi động trong lifespan API, có khóa chung chống dọn đua và cờ riêng `PUBLIC_API_CLEANUP_ENABLED=true`; tiếp tục dọn khi `PUBLIC_API_ENABLED=false`. Giữ ít nhất một API instance chạy tới khi hết dữ liệu tạm.

Reverse proxy cần location `/api/v1/` chuyển Authorization, không buffer SSE, không buffer upload trước backend; đặt upload/body/send/read timeout hữu hạn. Cấu hình Nginx trong repo có vị trí riêng cho API mới. Không public cổng model, processor hoặc database.

Overlay production truyền toàn bộ nhóm `PUBLIC_API_*` qua API và RQ worker; khi đổi quota hoặc retention phải reload cùng revision của blue/green API và worker. Không chỉ đổi biến ở container API vì worker/cleanup cần cùng giới hạn.

Trước production: smoke chuyển PDF native/scan/Word/Excel có ảnh/watermark; thử key sai/thu hồi và truy cập chéo project; tải ZIP mở đúng ảnh; kiểm tra hết hạn/dọn file; đo tải web/API đồng thời và điều chỉnh quota trong giới hạn phần cứng. Thiếu môi trường model/GPU không được coi unit test là bằng chứng đã kiểm chứng end-to-end.
