-- Nhóm đề để học sinh tìm nhanh khi lớp có nhiều bài.
alter table exams add column category text check (category in ('hk1', 'hk2', 'tn'));
-- Các câu nên hỏi tiếp, AI viết theo đúng cuộc trò chuyện vừa rồi.
alter table ai_messages add column suggestions jsonb not null default '[]';
