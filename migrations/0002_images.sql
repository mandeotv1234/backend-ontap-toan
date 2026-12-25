-- Ổ đĩa của máy chủ miễn phí bị xóa khi khởi động lại nên hình được giữ trong cơ sở dữ liệu.
-- Câu hỏi nhắc tới hình bằng Markdown: ![Hình](/api/images/<id>)
create table images (
  id uuid primary key default gen_random_uuid(),
  owner_id uuid not null references users on delete cascade,
  mime text not null,
  data bytea not null check (octet_length(data) <= 1048576),
  created_at timestamptz not null default now()
);
create index on images (owner_id);
