# Thiết kế

## Vai trò

| | Quản trị | Giáo viên | Học sinh |
|---|---|---|---|
| Tài khoản, hạn mức AI | có | | |
| Lớp, đề, giao bài, thống kê lớp | của mình | của mình | |
| Làm bài, luyện tập, câu sai, hỏi AI | | | có |

Học sinh tự đăng ký; giáo viên do quản trị tạo. Quyền được kiểm tra ở máy chủ cho từng yêu cầu.

## Quyết định chính

- Ba loại câu theo đề tốt nghiệp: trắc nghiệm, đúng/sai (0,1 / 0,25 / 0,5 / 1 theo số ý đúng), trả lời ngắn. Điểm quy về thang 10.
- Câu trong đề là bản chép từ ngân hàng, nên sửa ngân hàng không đổi đề đã giao. Sửa đáp án sau khi có bài nộp thì tự chấm lại.
- Đáp án không được gửi xuống trình duyệt khi đang làm bài. AI và luyện tập bị khóa khi học sinh đang mở một bài được giao.
- Hết giờ do máy chủ quyết định. Bài quá giờ được đóng khi có người mở tới, không có tác vụ nền, để Neon được ngủ.
- Hình lưu trong PostgreSQL (tối đa 1 MB, trình duyệt thu nhỏ trước) vì ổ đĩa Render miễn phí mất khi khởi động lại. Nội dung nhắc tới hình bằng Markdown nên đề bài, phương án và lời giải đều chèn được. AI vẽ hình bằng SVG.
- Trình duyệt gọi `/api` cùng tên miền (Vercel chuyển tiếp sang Render), nên cookie đăng nhập không bị chặn như cookie bên thứ ba.

## Chưa làm

Giám sát webcam, chấm bài tự luận từ ảnh, ứng dụng cài đặt, quên mật khẩu qua email (quản trị đặt lại giúp).
