-- Ba lớp cố định, mỗi lớp một giáo viên. Lớp có thể tạm chưa có giáo viên, và không mất theo tài khoản giáo viên.
alter table classes alter column teacher_id drop not null;
alter table classes drop constraint classes_teacher_id_fkey;
alter table classes add constraint classes_teacher_id_fkey foreign key (teacher_id) references users on delete set null;
insert into classes (name, grade, join_code)
  select n, g, 'LOP' || n from (values ('10A', 10), ('11A', 11), ('12A', 12)) v(n, g)
  where not exists (select 1 from classes c where c.name = v.n);

-- Khối của học sinh là khối tự khai; của giáo viên là khối của lớp được giao phụ trách.
create function work_grade(u users) returns int language sql stable as $$
  select case when u.role = 'student' then u.grade else (select min(c.grade) from classes c where c.teacher_id = u.id and not c.archived) end
$$;

-- Lượt luyện không tính giờ một bài của lớp: assignment_id để trống nên không lẫn vào điểm và thống kê của lớp.
alter table attempts add column practice_of uuid references assignments on delete cascade;
alter table attempts add constraint attempts_one_mode check (assignment_id is null or practice_of is null);
create unique index attempts_one_practice on attempts (practice_of, student_id) where submitted_at is null and practice_of is not null;

-- Lượt luyện cũng theo quy định hiện đáp án của giáo viên, nếu không thì luyện trước là xem được đáp án bài thi.
create or replace function attempt_reviewable(a attempts) returns boolean language sql stable as $$
  select a.submitted_at is not null and (coalesce(a.assignment_id, a.practice_of) is null or exists (
    select 1 from assignments s where s.id = coalesce(a.assignment_id, a.practice_of) and
      (s.show_answers = 'after_submit' or (s.show_answers = 'after_close' and s.closes_at < now()))))
$$;
