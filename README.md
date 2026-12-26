# Ôn Toán: backend

API cho web luyện đề Toán THPT (lớp 10 đến 12, chương trình 2018), có AI ra đề và giảng từng câu. Viết bằng Rust (Axum, SQLx, PostgreSQL). Giao diện ở repo `frontend-ontap-toan`. Các quyết định thiết kế: `docs/thiet-ke.md`.

## Chạy trên máy

Cần Rust (rustup), không cần Docker, dùng thẳng Neon.

1. Neon: **Connect** > tắt **Connection pooling** > chép chuỗi kết nối (tên máy chủ không có `-pooler`).
2. `cp .env.example .env` rồi điền `DATABASE_URL`, `ADMIN_EMAIL`, `ADMIN_PASSWORD`. Để `AI_PROVIDER=claude-code` thì máy cần có Claude Code đã đăng nhập (gõ `claude`).
3. `cargo run`, API chạy ở http://localhost:8080.

Lần chạy đầu tự tạo bảng, tài khoản quản trị và câu hỏi mẫu. File `.env` không được đưa lên git. Nên có một nhánh (branch) Neon riêng để chạy thử.

## Đưa lên Render

New > Blueprint > chọn repo này (đọc `render.yaml`), điền các biến được hỏi. Từ đó mỗi lần push lên `main` là tự deploy.

Gói miễn phí ngủ sau 15 phút không có người dùng, lần mở đầu sau đó chờ khoảng một phút. Trước giờ thi nên mở web trước vài phút.

## Redis

`REDIS_URL` (Upstash, dạng `rediss://default:MAT_KHAU@MAY_CHU:6379`, hai chữ s) giữ phiên thi có tính giờ để bài tự nộp khi hết giờ dù học sinh đã tắt máy. Bỏ trống thì web vẫn chạy.

## Cập nhật cơ sở dữ liệu

Dùng migration của SQLx. Mỗi lần backend khởi động (cả khi deploy), các file chưa chạy trong `migrations/` được chạy lần lượt rồi web mới mở. File đã chạy được ghi nhớ trong bảng `_sqlx_migrations`.

Muốn đổi cấu trúc: thêm file mới, ví dụ `migrations/0003_ten_thay_doi.sql`. **Không sửa file đã deploy**, vì SQLx so mã kiểm tra và sẽ từ chối khởi động. Migration lỗi thì bản mới không lên, bản cũ vẫn chạy. Vì hai bản chạy song song trong lúc deploy, nên thêm cột trước, bản sau mới xóa cột cũ.

## AI

- Đổi model bằng `AI_MODEL_GENERATE` (ra đề, mặc định Opus 5.6 để đáp án chắc) và `AI_MODEL_CHAT` (giảng bài, mặc định Haiku 5.5 vì rẻ và nhanh). Hạn mức mỗi ngày chỉnh ở trang **Quản trị**.
- **Không dùng API key:** `AI_PROVIDER=claude-code` gọi thẳng Claude Code đã đăng nhập trên máy thầy, tính vào gói Claude của thầy. Đề ghi vào Neon nên hiện ngay trên web đã deploy. Ở chế độ này backend chỉ nghe ở `127.0.0.1` và chỉ giáo viên dùng được AI: điều khoản của Anthropic không cho phục vụ người khác bằng gói cá nhân. Không đặt biến này trên Render.
- **Có `ANTHROPIC_API_KEY`** (và không đặt `AI_PROVIDER`): AI chạy trên máy chủ, học sinh cũng hỏi được từng câu.
- **Cổng LLM tương thích Anthropic:** đặt `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL` và hai tên model của cổng đó. Model phải trả được JSON theo schema (`output_config.format`), nếu không thì tạo đề sẽ báo lỗi.
- **Không có cả hai:** trang Tạo đề cho chép yêu cầu đầy đủ sang Claude rồi dán kết quả về.
- Câu AI giải lại không khớp, và câu có hình do AI vẽ, phải được giáo viên xác nhận thì mới duyệt được đề.

## Kiểm tra

```bash
cargo test && cargo clippy --all-targets
ADMIN_EMAIL=... ADMIN_PASSWORD=... node scripts/smoke.mjs   # backend đang chạy; tạo dữ liệu thử, đừng chạy vào dữ liệu thật
```
