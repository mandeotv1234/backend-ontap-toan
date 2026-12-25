create table users (
  id uuid primary key default gen_random_uuid(),
  email text not null unique check (email = lower(email)),
  name text not null,
  password_hash text not null,
  role text not null check (role in ('admin','teacher','student')),
  grade int check (grade between 10 and 12),
  active boolean not null default true,
  created_at timestamptz not null default now()
);
create table sessions (
  token_hash text primary key,
  user_id uuid not null references users on delete cascade,
  expires_at timestamptz not null
);
create index on sessions (user_id);

create table settings (key text primary key, value int not null);
insert into settings values ('student_chat_daily', 30), ('student_gen_daily', 2), ('teacher_gen_daily', 20);

create table classes (
  id uuid primary key default gen_random_uuid(),
  teacher_id uuid not null references users on delete cascade,
  name text not null,
  grade int not null check (grade between 10 and 12),
  join_code text not null unique,
  archived boolean not null default false,
  created_at timestamptz not null default now()
);
create index on classes (teacher_id);
create table class_members (
  class_id uuid not null references classes on delete cascade,
  student_id uuid not null references users on delete cascade,
  joined_at timestamptz not null default now(),
  primary key (class_id, student_id)
);
create index on class_members (student_id);

create table bank_questions (
  id uuid primary key default gen_random_uuid(),
  owner_id uuid not null references users on delete cascade,
  kind text not null check (kind in ('mcq','tf','short')),
  grade int not null check (grade between 10 and 12),
  topic text not null,
  level text not null check (level in ('NB','TH','VD','VDC')),
  stem text not null,
  options jsonb not null default '[]',
  answer jsonb not null,
  solution text not null default '',
  is_public boolean not null default false,
  created_at timestamptz not null default now()
);
create index on bank_questions (owner_id, created_at desc);
create index on bank_questions (grade, topic) where is_public;

create table exams (
  id uuid primary key default gen_random_uuid(),
  owner_id uuid not null references users on delete cascade,
  title text not null,
  description text not null default '',
  grade int not null check (grade between 10 and 12),
  duration_min int check (duration_min between 1 and 300),
  kind text not null default 'exam' check (kind in ('exam','practice')),
  status text not null default 'draft' check (status in ('draft','published')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index on exams (owner_id, updated_at desc);

-- Câu trong đề là bản sao riêng: sửa ngân hàng không làm đổi đề đã thi.
create table exam_questions (
  id uuid primary key default gen_random_uuid(),
  exam_id uuid not null references exams on delete cascade,
  position int not null,
  kind text not null check (kind in ('mcq','tf','short')),
  topic text not null,
  level text not null check (level in ('NB','TH','VD','VDC')),
  stem text not null,
  options jsonb not null default '[]',
  answer jsonb not null,
  solution text not null default '',
  points double precision not null check (points > 0),
  review_flag text
);
create index on exam_questions (exam_id, position);

create table assignments (
  id uuid primary key default gen_random_uuid(),
  exam_id uuid not null references exams on delete cascade,
  class_id uuid not null references classes on delete cascade,
  opens_at timestamptz not null default now(),
  closes_at timestamptz,
  max_attempts int not null default 1 check (max_attempts between 1 and 20),
  shuffle boolean not null default true,
  show_answers text not null default 'after_submit' check (show_answers in ('after_submit','after_close','never')),
  created_at timestamptz not null default now(),
  check (closes_at is null or closes_at > opens_at),
  check (show_answers <> 'after_close' or closes_at is not null)
);
create index on assignments (class_id);
create index on assignments (exam_id);

create table attempts (
  id uuid primary key default gen_random_uuid(),
  assignment_id uuid references assignments on delete cascade,
  exam_id uuid not null references exams on delete cascade,
  student_id uuid not null references users on delete cascade,
  layout jsonb not null,
  started_at timestamptz not null default now(),
  deadline_at timestamptz,
  submitted_at timestamptz,
  score double precision,
  tab_leaves int not null default 0
);
create unique index attempts_one_open on attempts (assignment_id, student_id) where submitted_at is null and assignment_id is not null;
create index on attempts (student_id, started_at desc);
create index on attempts (exam_id);
create index on attempts (deadline_at) where submitted_at is null;

create table attempt_answers (
  attempt_id uuid not null references attempts on delete cascade,
  question_id uuid not null references exam_questions on delete cascade,
  response jsonb,
  flagged boolean not null default false,
  earned double precision,
  correct boolean,
  primary key (attempt_id, question_id)
);
create index on attempt_answers (question_id);

create function attempt_reviewable(a attempts) returns boolean language sql stable as $$
  select a.submitted_at is not null and (a.assignment_id is null or exists (
    select 1 from assignments s where s.id = a.assignment_id and
      (s.show_answers = 'after_submit' or (s.show_answers = 'after_close' and s.closes_at < now()))))
$$;

create table ai_jobs (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null references users on delete cascade,
  status text not null default 'running' check (status in ('running','done','failed')),
  step text not null default '',
  exam_id uuid references exams on delete set null,
  error text,
  created_at timestamptz not null default now()
);
create index on ai_jobs (user_id);
create table ai_messages (
  id bigint generated always as identity primary key,
  attempt_id uuid not null references attempts on delete cascade,
  question_id uuid not null references exam_questions on delete cascade,
  role text not null check (role in ('user','assistant')),
  content text not null,
  created_at timestamptz not null default now()
);
create index on ai_messages (attempt_id, question_id, id);
create table ai_usage (
  user_id uuid not null references users on delete cascade,
  day date not null,
  kind text not null,
  calls int not null default 0,
  input_tokens bigint not null default 0,
  output_tokens bigint not null default 0,
  primary key (user_id, day, kind)
);
