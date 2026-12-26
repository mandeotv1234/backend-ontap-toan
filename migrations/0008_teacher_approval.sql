-- Giáo viên tự đăng ký phải chờ quản trị viên duyệt. Trong lúc chờ, cột grade là khối xin dạy.
alter table users add column pending boolean not null default false;
alter table users add constraint users_pending_teacher check (not pending or role = 'teacher');
create index on users (created_at) where pending;
