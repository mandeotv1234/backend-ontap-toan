-- Một lớp có thể có nhiều giáo viên ngang quyền; mỗi giáo viên vẫn chỉ phụ trách một lớp nên khóa chính là teacher_id.
create table class_teachers (
  teacher_id uuid primary key references users on delete cascade,
  class_id uuid not null references classes on delete cascade
);
create index on class_teachers (class_id);
insert into class_teachers (teacher_id, class_id)
  select distinct on (teacher_id) teacher_id, id from classes where teacher_id is not null order by teacher_id, archived, grade;

create or replace function work_grade(u users) returns int language sql stable as $$
  select case when u.role = 'student' then u.grade else (select c.grade from class_teachers t join classes c on c.id = t.class_id where t.teacher_id = u.id and not c.archived) end
$$;
-- classes.teacher_id không còn dùng, giữ lại để bản cũ vẫn chạy được trong lúc deploy.
