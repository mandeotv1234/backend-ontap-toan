# Thiết kế

## Vai trò

| | Quản trị | Giáo viên | Học sinh |
|---|---|---|---|
| Tài khoản, hạn mức AI | có | | |
| Chọn giáo viên cho lớp | có | | |
| Đề, giao bài, thống kê lớp | của mình | lớp mình phụ trách | |
| Làm bài, luyện tập, câu sai, hỏi AI | | | có |

Học sinh tự đăng ký; giáo viên do quản trị tạo. Quyền được kiểm tra ở máy chủ cho từng yêu cầu.

## Quyết định chính

- Ba lớp cố định 10A, 11A, 12A (tạo bằng migration), mỗi lớp có thể có nhiều giáo viên ngang quyền (bảng `class_teachers`), mỗi giáo viên chỉ một lớp. Các giáo viên cùng lớp cùng thấy học sinh, bài đã giao và kết quả, cùng sửa được lịch; nội dung đề vẫn chỉ người soạn sửa được. Giáo viên chỉ ra đề cho khối của lớp mình. Học sinh chỉ thấy lớp của khối mình, không cần mã; làm bài của lớp nào thì có tên trong lớp đó.
- Mỗi bài của lớp có hai cách làm. **Thi có tính giờ** (`attempts.assignment_id`): có hạn nộp, giới hạn lượt, vào điểm lớp. **Luyện thi** (`attempts.practice_of`): không giờ, không giới hạn lượt, không vào điểm lớp. Cả hai theo cùng quy định hiện đáp án.

- Ba loại câu theo đề tốt nghiệp: trắc nghiệm, đúng/sai (0,1 / 0,25 / 0,5 / 1 theo số ý đúng), trả lời ngắn. Điểm quy về thang 10.
- Câu trong đề là bản chép từ ngân hàng, nên sửa ngân hàng không đổi đề đã giao. Sửa đáp án sau khi có bài nộp thì tự chấm lại.
- Đáp án không được gửi xuống trình duyệt khi đang làm bài. AI và luyện tập bị khóa khi học sinh đang mở một bài được giao.
- Hết giờ do máy chủ quyết định. Mỗi lượt thi có một phiên trong Redis (`src/session.rs`); máy chủ ngủ tới đúng giờ hết của bài gần nhất rồi nộp hộ, nên không phải hỏi Neon liên tục. Câu trả lời và hạn nộp vẫn nằm ở PostgreSQL: Redis lỗi, hoặc Render đang ngủ, thì bài được nộp hộ khi có người mở web, giờ nộp vẫn tính đúng hạn.
- Hình lưu trong PostgreSQL (tối đa 1 MB, trình duyệt thu nhỏ trước) vì ổ đĩa Render miễn phí mất khi khởi động lại. Nội dung nhắc tới hình bằng Markdown nên đề bài, phương án và lời giải đều chèn được. AI vẽ hình bằng SVG.
- Trình duyệt gọi `/api` cùng tên miền (Vercel chuyển tiếp sang Render), nên cookie đăng nhập không bị chặn như cookie bên thứ ba.

## Chưa làm

Giám sát webcam, chấm bài tự luận từ ảnh, ứng dụng cài đặt, quên mật khẩu qua email (quản trị đặt lại giúp).
