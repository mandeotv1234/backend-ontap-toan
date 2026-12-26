-- Lần cuối người dùng gửi yêu cầu, ghi nhiều nhất mỗi phút một lần.
alter table users add column last_seen_at timestamptz;
create index on users (last_seen_at);
-- Từ lúc nào thì được hỏi khảo sát tiếp: trả lời rồi thì nghỉ 14 ngày, bấm để sau thì nghỉ 3 ngày.
alter table users add column survey_after timestamptz not null default now();
-- Lần cuối lưu câu trả lời, để biết ai đang luyện thật và ai đã bỏ dở.
alter table attempts add column active_at timestamptz;

-- Bài thi tính giờ còn hạn, hoặc bài luyện vừa có thao tác trong 15 phút.
create view live_attempts as
  select id, assignment_id, practice_of, exam_id, student_id, started_at, deadline_at, tab_leaves, coalesce(active_at, started_at) active_at
  from attempts where submitted_at is null and case when assignment_id is null then coalesce(active_at, started_at) > now() - interval '15 minutes' else coalesce(deadline_at > now(), true) end;

create table feedback (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null references users on delete cascade,
  attempt_id uuid references attempts on delete set null,
  rating int not null check (rating between 1 and 5),
  ease int check (ease between 1 and 5),
  helpful int check (helpful between 1 and 5),
  ai int check (ai between 1 and 5),
  difficulty text check (difficulty in ('easy', 'right', 'hard')),
  wants text[] not null default '{}',
  comment text not null default '',
  created_at timestamptz not null default now(),
  read_at timestamptz
);
create index on feedback (created_at desc);
create index on feedback (user_id, created_at);
