-- Gợi ý mở đầu khi hỏi AI, viết riêng cho từng câu và từng câu trả lời. Ai trả lời giống nhau thì dùng chung.
create table ai_starters (
  question_id uuid not null references exam_questions on delete cascade,
  key text not null,
  suggestions jsonb not null,
  primary key (question_id, key)
);
