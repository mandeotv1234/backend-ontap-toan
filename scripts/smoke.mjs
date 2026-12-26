// Kiểm tra API từ đầu đến cuối. Chỉ chạy với cơ sở dữ liệu thử vì sẽ tạo tài khoản và đề mẫu.
// API=http://localhost:8080 ADMIN_EMAIL=... ADMIN_PASSWORD=... node scripts/smoke.mjs
import assert from 'node:assert/strict'
const API = (process.env.API ?? 'http://localhost:8080') + '/api'
const run = Date.now()
class Client {
  cookie = ''
  async call(method, path, body, want = 200) {
    const r = await fetch(API + path, { method, headers: { cookie: this.cookie, ...(body !== undefined && { 'content-type': 'application/json' }) }, body: body === undefined ? undefined : JSON.stringify(body) })
    const set = r.headers.get('set-cookie')
    if (set) this.cookie = set.split(';')[0]
    const text = await r.text()
    assert.equal(r.status, want, `${method} ${path}: ${text.slice(0, 300)}`)
    try { return JSON.parse(text) } catch { return text }
  }
  get = (p, w) => this.call('GET', p, undefined, w)
  post = (p, b, w) => this.call('POST', p, b, w)
  put = (p, b, w) => this.call('PUT', p, b, w)
  del = (p, w) => this.call('DELETE', p, undefined, w)
}
const step = (s) => console.log('ok  ' + s)
const admin = new Client(), t1 = new Client(), t2 = new Client(), s1 = new Client(), s2 = new Client()

await new Client().get('/me', 401)
await admin.post('/auth/login', { email: process.env.ADMIN_EMAIL, password: process.env.ADMIN_PASSWORD })
for (const [c, n] of [[t1, 't1'], [t2, 't2']]) {
  await admin.post('/admin/users', { email: `${n}.${run}@test.vn`, name: `Giáo viên ${n}`, password: 'Matkhau@123', role: 'teacher' })
  await c.post('/auth/login', { email: `${n}.${run}@test.vn`, password: 'Matkhau@123' })
}
for (const [c, n] of [[s1, 's1'], [s2, 's2']]) {
  const u = await c.post('/auth/register', { email: `${n}.${run}@test.vn`, name: `Học sinh ${n}`, password: 'Matkhau@123', grade: 12, role: 'admin' })
  assert.equal(u.role, 'student')
}
await new Client().post('/auth/login', { email: `s1.${run}@test.vn`, password: 'sai-mat-khau' }, 401)
for (const bad of [{ password: 'matkhau123' }, { email: 'sai-email' }, { name: 'A' }]) await new Client().post('/auth/register', { email: `x.${run}@test.vn`, name: 'Học sinh', password: 'Matkhau@123', grade: 12, ...bad }, 400)
step('đăng ký, đăng nhập, tự đăng ký không lên được quyền cao hơn')

// Giáo viên tự đăng ký phải chờ duyệt
const t3 = new Client(), who = { email: `t3.${run}@test.vn`, password: 'Matkhau@123' }
assert.deepEqual(await t3.post('/auth/register', { ...who, name: 'Giáo viên t3', grade: 10, role: 'teacher' }), { pending: true })
await t3.get('/me', 401)
await t3.post('/auth/login', { ...who, password: 'sai' }, 401)
await t3.post('/auth/login', who, 403)
const ask = async () => (await admin.get(`/admin/users?show=pending&q=t3.${run}`)).items[0]
const wait3 = await ask()
assert(wait3.pending && wait3.grade === 10, JSON.stringify(wait3))
assert((await admin.get('/admin/overview')).pending >= 1)
const room10 = (await admin.get('/admin/classes')).classes.find((c) => c.grade === 10)
assert(!(await admin.get('/admin/classes')).teachers.some((t) => t.id === wait3.id))
await admin.put(`/admin/classes/${room10.id}`, { teacher_id: wait3.id }, 400)
await admin.put(`/admin/users/${wait3.id}`, { role: 'teacher', active: true })
await t3.post('/auth/login', who, 403)
await s1.post(`/admin/users/${wait3.id}/decision`, { approve: true }, 403)
await admin.post(`/admin/users/${wait3.id}/decision`, { approve: false })
await t3.post('/auth/login', who, 401)
await t3.post('/auth/register', { ...who, name: 'Giáo viên t3', grade: 10, role: 'teacher' })
const again3 = await ask()
await admin.post(`/admin/users/${again3.id}/decision`, { approve: true, class_id: room10.id })
await admin.post(`/admin/users/${again3.id}/decision`, { approve: false }, 409)
await t3.post('/auth/login', who)
assert.deepEqual([(await t3.get('/me')).role, (await t3.get('/me')).grade], ['teacher', 10])
step('giáo viên đăng ký, chờ duyệt, từ chối, duyệt kèm giao lớp')

for (const p of ['/exams', '/bank', '/classes', '/teacher/home', '/admin/users']) await s1.get(p, 403)
await t1.get('/admin/users', 403)
await t1.get('/student/stats', 403)
for (const p of ['/admin/overview', '/admin/feedback', '/admin/settings']) { await s1.get(p, 403); await t1.get(p, 403) }
await t1.get('/student/survey', 403)
step('chặn sai vai trò')

// Ba lớp cố định: giao lớp 12 cho t1, lớp 11 cho t2
await t1.post('/exams', { title: 'x', grade: 12 }, 403)
await t1.get('/admin/classes', 403)
const ids = {}
for (const [c, n] of [[t1, 't1'], [t2, 't2']]) ids[n] = (await c.get('/me')).id
const room = (g) => admin.get('/admin/classes').then((r) => r.classes.find((c) => c.grade === g))
const cls = (await room(12)).id, cls11 = (await room(11)).id
await admin.put(`/admin/classes/${cls}`, { teacher_id: (await s1.get('/me')).id }, 400)
await admin.put(`/admin/classes/${cls}`, { teacher_id: ids.t2 })
await admin.put(`/admin/classes/${cls11}`, { teacher_id: ids.t1 })
await admin.put(`/admin/classes/${cls}`, { teacher_id: ids.t1 }) // đổi chéo
assert.equal((await room(11)).teacher_id, ids.t2)
assert.equal((await t1.get('/me')).grade, 12)
assert.deepEqual((await s1.get('/student/classes')).map((c) => c.name), ['10A', '11A', '12A'])
for (const [p, b] of [['/exams', { title: 'x' }], ['/ai/question', { instruction: 'một câu đạo hàm' }]]) await t1.post(p, { ...b, grade: 11 }, 403)
await t1.post('/bank', { kind: 'short', topic: 'x', level: 'NB', stem: 'x', answer: '1', grade: 10 }, 403)
await t2.get(`/classes/${cls}`, 404)
const { id: exam } = await t1.post('/exams', { title: 'Đề thử', grade: 12, duration_min: 45 })
const base = { topic: 'Nguyên hàm và tích phân', level: 'TH', solution: 'BIMAT' }
await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'mcq', stem: 'M', options: ['a', 'b'], answer: 0 }, 400)
const opts = ['o0', 'o1', 'o2', 'o3']
const { id: q1 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'mcq', stem: 'M', options: opts, answer: 2, points: 3 })
const { id: q2 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'tf', stem: 'T', options: opts, answer: [true, false, true, false], points: 4 })
const { id: q3 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'short', stem: 'S', answer: '2,5', points: 3 })
await t1.put(`/exams/${exam}`, { title: 'Đề thử', grade: 11, duration_min: 45 }, 403)
await t2.get(`/exams/${exam}`, 404)
await t2.put(`/exams/${exam}/questions/${q1}`, { ...base, kind: 'mcq', stem: 'hack', options: opts, answer: 0 }, 404)
const assign = { class_ids: [cls], closes_at: new Date(Date.now() + 3600e3).toISOString(), max_attempts: 1, shuffle: true, show_answers: 'after_close' }
await t1.post(`/exams/${exam}/assign`, assign, 400)
await t1.post(`/exams/${exam}/publish`, { published: true })
await t2.post(`/exams/${exam}/assign`, assign, 404)
await t1.post(`/exams/${exam}/assign`, assign)
step('mỗi giáo viên một lớp, chỉ ra đề khối mình; soạn, duyệt, giao; giáo viên khác không đụng được')

const asg = (await t1.get(`/exams/${exam}`)).assignments[0].id
assert((await s1.get('/student/assignments')).some((a) => a.id === asg && a.class_id === cls))
// Luyện trước: không giờ, không lộ đáp án vì thầy đặt hiện sau khi đóng, không vào kết quả lớp
const [{ id: free }, { id: free2 }] = await Promise.all([s1.post(`/student/assignments/${asg}/practice`), s1.post(`/student/assignments/${asg}/practice`)])
assert.equal(free, free2)
let f = await s1.get(`/attempts/${free}`)
assert(f.deadline_at === null && f.practice_of === asg)
await s1.post(`/attempts/${free}/submit`, {})
f = await s1.get(`/attempts/${free}`)
assert(!f.reviewable && !f.questions && f.show_answers === 'after_close')
assert.equal((await t1.get(`/assignments/${asg}`)).students.find((x) => x.name === 'Học sinh s1').attempts, 0)
step('luyện không tính giờ')
await s2.post(`/student/assignments/${asg}/practice`)
const [{ id: att }, { id: same }] = await Promise.all([s1.post(`/student/assignments/${asg}/start`, {}), s1.post(`/student/assignments/${asg}/start`, {})])
const live = (await admin.get('/admin/overview')).live.find((x) => x.id === att)
assert(live?.timed && live.deadline_at && live.questions > 0 && live.class_name === '12A', JSON.stringify(live))
assert.equal((await admin.get(`/admin/users?show=doing&q=s1.${run}`)).items[0].doing, live.title)
assert.equal(att, same)
let v = await s1.get(`/attempts/${att}`)
assert.equal(v.questions.length, 3)
assert(Math.abs(Date.parse(v.deadline_at) - Date.parse(v.started_at) - 45 * 60e3) < 2000)
await s1.post(`/student/assignments/${asg}/practice`, {}, 423)
assert(!JSON.stringify(v).includes('BIMAT') && v.questions.every((q) => !('answer' in q)))
await s2.get(`/attempts/${att}`, 404)
await t1.get(`/teacher/attempts/${att}`, 404)
step('thi tính giờ: có hạn nộp, đang thi không mở được bản luyện, không lộ đáp án')

const shown = v.questions.find((q) => q.id === q1).options.indexOf('o2')
await s1.put(`/attempts/${att}`, { items: [{ question_id: q1, response: 9 }] }, 400)
await s1.put(`/attempts/${att}`, { items: [{ question_id: q1, response: shown, flagged: true }, { question_id: q2, response: [true, false, true, true] }] })
v = await s1.get(`/attempts/${att}`)
assert.equal(v.questions.find((q) => q.id === q1).response, shown)
await s1.post(`/attempts/${att}/leave`)
await s1.post('/student/practice', { grade: 12, count: 5 }, 423)
await s1.post(`/attempts/${att}/submit`, { items: [{ question_id: q3, response: '2.5' }] })
await s1.put(`/attempts/${att}`, { items: [] }, 409)
v = await s1.get(`/attempts/${att}`)
assert.equal(v.score, 8) // 3 + 4*0,5 + 3
assert(!v.reviewable && !v.questions)
await s1.get(`/attempts/${att}/questions/${q1}/chat`, 404)
await s1.post(`/student/assignments/${asg}/start`, {}, 400)
step('lưu, nộp, chấm đúng 8 điểm; chưa đóng bài thì chưa xem được đáp án')

await t1.put(`/assignments/${asg}`, { ...assign, show_answers: 'after_submit' })
v = await s1.get(`/attempts/${att}`)
const r1 = v.questions.find((q) => q.id === q1)
assert(v.reviewable && r1.answer === shown && r1.correct && r1.solution === 'BIMAT')
const res = await t1.get(`/assignments/${asg}`)
assert.equal(res.students.filter((x) => x.email.includes(run)).length, 2)
assert.equal(res.students[0].score, 8)
assert.equal(res.students[0].tab_leaves, 1)
assert.deepEqual(res.questions[0].picks, [0, 0, 1, 0])
await t2.get(`/assignments/${asg}`, 404)
await t2.get(`/teacher/attempts/${att}`, 404)
assert.deepEqual(v.tries.map((x) => [x.id, x.practice]), [[free, true], [att, false]])
assert.deepEqual((await t1.get(`/teacher/attempts/${att}`)).tries.map((x) => x.id), [att]) // thầy cô không thấy lần luyện
const row = (await s1.get('/student/assignments')).find((a) => a.id === asg)
assert.deepEqual([row.done, row.last_id], [2, att])
assert.deepEqual((await s2.get('/student/assignments')).find((a) => a.id === asg).done, 0)
await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'short', stem: 'S', answer: '1' }, 409)
await t1.del(`/exams/${exam}`, 409)
const fix = await t1.put(`/exams/${exam}/questions/${q2}`, { ...base, kind: 'tf', stem: 'T', options: opts, answer: [true, false, true, true], points: 4 })
assert.equal(fix.regraded, 2) // cả lượt luyện lẫn lượt thi
assert.equal((await s1.get(`/attempts/${att}`)).score, 10)
step('xem lại, thống kê, sửa đáp án tự chấm lại')

const me = await s1.get('/student/stats')
assert.equal(me.streak, 1)
assert.equal(me.attempts, 2)
assert.equal(me.weeks.length, 8)
assert.equal(me.weeks.at(-1).attempts, 2)
assert.deepEqual(me.kinds.find((k) => k.kind === 'mcq'), { kind: 'mcq', total: 2, rate: 0.5, correct: 1, partial: 0, blank: 1 })
const s1id = (await s1.get('/me')).id
assert.equal((await t1.get(`/teacher/students/${s1id}`)).stats.attempts, 1)
await t2.get(`/teacher/students/${s1id}`, 404)
const { id: pr } = await s1.post('/student/practice', { grade: 12, count: 5 })
await s1.post(`/attempts/${pr}/submit`, {})
v = await s1.get(`/attempts/${pr}`)
assert(v.reviewable && v.score === 0 && v.questions.length === 5)
const wrong = await s1.get('/student/mistakes')
assert.equal(wrong.length, 5)
await s2.post('/student/mistakes', { question_ids: wrong.map((w) => w.question_id) }, 400)
const { id: again } = await s1.post('/student/mistakes', { question_ids: [wrong[0].question_id] })
assert.equal((await s1.get(`/attempts/${again}`)).questions.length, 1)
step('thống kê cá nhân, luyện tập, sổ câu sai')

const { id: copy } = await t1.post(`/exams/${exam}/duplicate`)
assert.equal((await t1.post(`/exams/${copy}/to-bank`, { ids: (await t1.get(`/exams/${copy}`)).questions.map((q) => q.id) })).added, 3)
const mine = (await t1.get('/bank?q=M')).find((q) => q.mine)
assert(!(await t2.get('/bank?q=M')).some((q) => q.id === mine.id))
assert.equal((await t2.post(`/exams/${(await t2.post('/exams', { title: 'x', grade: 11 })).id}/from-bank`, { ids: [mine.id] })).added, 0)
const pasted = JSON.stringify({ title: 'Dán', grade: 12, duration_min: 15, questions: [{ kind: 'short', topic: 'x', level: 'NB', stem: '$\\frac12$', short_answer: '0.5' }] })
assert.equal((await t1.post('/exams/import', { text: '```json\n' + pasted + '\n```' })).added, 1)
await t1.post('/exams/import', { text: 'không phải json' }, 400)
for (const c of [t1, t2, s1, admin]) { await c.get('/ai/status'); await c.get('/topics') }
await t1.get('/teacher/home'); await admin.get('/admin/overview'); await s1.get('/student/history')
step('ngân hàng câu hỏi riêng tư, nhập đề dán tay')

const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64')
const up = (c, body) => fetch(API + '/images', { method: 'POST', headers: { cookie: c.cookie }, body })
assert.equal((await up(s1, png)).status, 403)
assert.equal((await up(t1, '<svg onload="alert(1)"></svg>')).status, 400)
const { markdown } = await (await up(t1, png)).json()
const src = markdown.match(/\/api(\/images\/[^)]+)/)[1]
await s1.get(src)
await new Client().get(src, 401)
await t1.put(`/exams/${exam}/questions/${q1}`, { ...base, kind: 'mcq', stem: 'M\n\n' + markdown, options: opts, answer: 2, points: 3 })
step('hình trong câu hỏi')

if ((await t1.get('/ai/status')).enabled && process.env.TEST_AI) {
  const wait = async (c, id) => { for (;;) { const j = await c.get(`/ai/jobs/${id}`); if (j.status !== 'running') return j; await new Promise((r) => setTimeout(r, 300)) } }
  const { id } = await t1.post('/ai/exams', { prompt: '3 câu đạo hàm lớp 11', grade: 11 })
  await t2.get(`/ai/jobs/${id}`, 404)
  const j = await wait(t1, id)
  assert.equal(j.status, 'done', j.error)
  const e = await t1.get(`/exams/${j.exam_id}`)
  assert(e.questions.length > 0 && e.status === 'draft' && e.grade === 12)
  console.log('    cờ kiểm tra:', e.questions.map((q) => q.review_flag))
  await t1.post('/ai/question', { instruction: 'một câu đạo hàm', grade: 12 })
  const first = await s1.get(`/attempts/${att}/questions/${q1}/suggestions`)
  assert(first.length >= 3 && first.length <= 4 && first.every((x) => typeof x === 'string'), JSON.stringify(first))
  assert.deepEqual(await s1.get(`/attempts/${att}/questions/${q1}/suggestions`), first)
  await s2.get(`/attempts/${att}/questions/${q1}/suggestions`, 404)
  const chat = await s1.post(`/attempts/${att}/questions/${q1}/chat`, { message: 'Giải thích giúp mình' })
  assert(chat.includes('"done":true'), chat)
  assert(!chat.includes('GOI_Y'), chat)
  const msgs = await s1.get(`/attempts/${att}/questions/${q1}/chat`)
  assert(msgs.length === 2 && !msgs[1].content.includes('<<<') && msgs[1].suggestions.length === 3, JSON.stringify(msgs))
  await s2.post(`/attempts/${att}/questions/${q1}/chat`, { message: 'xem trộm' }, 404)
  step('AI tạo đề, soạn một câu, giải thích')
}
// Khảo sát và trang quản trị
assert.equal((await s1.get('/student/survey')).due, true)
await s1.post('/student/survey/later', {})
assert.equal((await s1.get('/student/survey')).due, false)
for (const b of [{ rating: 6 }, { rating: 4, wants: ['la'] }, { rating: 4, wants: ['video', 'video'] }]) await s1.post('/student/survey', b, 400)
await s2.post('/student/survey', { rating: 4, attempt_id: att }, 404)
assert.equal((await s2.get('/student/survey')).due, true, 'gửi hỏng thì không được tính là đã trả lời')
const word = `góp ý ${run}`
await s1.post('/student/survey', { rating: 2, ease: 4, difficulty: 'hard', wants: ['video', 'plan'], comment: word, attempt_id: att })
const fb = (await admin.get('/admin/feedback?days=30&show=unread')).items.find((x) => x.comment === word)
assert(fb.exam && fb.difficulty === 'hard' && fb.wants.length === 2 && fb.read_at === null, JSON.stringify(fb))
await admin.put(`/admin/feedback/${fb.id}`, { read: true })
const has = async (show) => (await admin.get(`/admin/feedback?show=${show}`)).items.some((x) => x.id === fb.id)
assert.deepEqual([await has('unread'), await has('low'), await has('comment'), await has('')], [false, true, true, true])
for (let i = 0; i < 4; i++) await s1.post('/student/survey', { rating: 5 })
await s1.post('/student/survey', { rating: 5 }, 400)
const seen = await admin.get(`/admin/users?q=s1.${run}`)
assert(seen.total === 1 && seen.items[0].online && seen.items[0].attempts > 0, JSON.stringify(seen))
assert.equal((await admin.get(`/admin/users?q=${run}&role=teacher`)).total, 3)
const view = await admin.get('/admin/overview')
assert(view.online >= 1 && view.new_week >= 2 && view.days.length === 14 && view.days.at(-1).signups >= 2 && view.days.reduce((n, d) => n + d.submitted, 0) > 0, JSON.stringify(view))
step('khảo sát học sinh, trang quản trị')

await s1.put('/me/password', { current: 'Matkhau@123', next: 'Matkhau@moi1' })
await s1.get('/me')
await admin.put(`/admin/users/${s1id}`, { role: 'student', active: false })
await s1.get('/me', 401)
step('đổi mật khẩu, khóa tài khoản có hiệu lực ngay')
console.log('Tất cả đều đạt')
