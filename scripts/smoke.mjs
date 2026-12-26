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

for (const p of ['/exams', '/bank', '/classes', '/teacher/home', '/admin/users']) await s1.get(p, 403)
await t1.get('/admin/users', 403)
await t1.get('/student/stats', 403)
step('chặn sai vai trò')

const { id: cls } = await t1.post('/classes', { name: '12A1', grade: 12 })
const info = await t1.get(`/classes/${cls}`)
await t2.get(`/classes/${cls}`, 404)
const { id: exam } = await t1.post('/exams', { title: 'Đề thử', grade: 12, duration_min: 45 })
const base = { topic: 'Nguyên hàm và tích phân', level: 'TH', solution: 'BIMAT' }
await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'mcq', stem: 'M', options: ['a', 'b'], answer: 0 }, 400)
const opts = ['o0', 'o1', 'o2', 'o3']
const { id: q1 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'mcq', stem: 'M', options: opts, answer: 2, points: 3 })
const { id: q2 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'tf', stem: 'T', options: opts, answer: [true, false, true, false], points: 4 })
const { id: q3 } = await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'short', stem: 'S', answer: '2,5', points: 3 })
await t2.get(`/exams/${exam}`, 404)
await t2.put(`/exams/${exam}/questions/${q1}`, { ...base, kind: 'mcq', stem: 'hack', options: opts, answer: 0 }, 404)
const assign = { class_ids: [cls], closes_at: new Date(Date.now() + 3600e3).toISOString(), max_attempts: 1, shuffle: true, show_answers: 'after_close' }
await t1.post(`/exams/${exam}/assign`, assign, 400)
await t1.post(`/exams/${exam}/publish`, { published: true })
await t2.post(`/exams/${exam}/assign`, assign, 404)
await t1.post(`/exams/${exam}/assign`, assign)
step('tạo lớp, soạn đề, duyệt, giao; giáo viên khác không đụng được')

assert.deepEqual(await s1.get('/student/assignments'), [])
const asg = (await t1.get(`/exams/${exam}`)).assignments[0].id
await s1.post(`/student/assignments/${asg}/start`, {}, 404)
await s1.post('/student/classes', { code: 'SAIMA' }, 400)
await s1.post('/student/classes', { code: info.join_code.toLowerCase() })
await s2.post('/student/classes', { code: info.join_code })
const [{ id: att }, { id: same }] = await Promise.all([s1.post(`/student/assignments/${asg}/start`, {}), s1.post(`/student/assignments/${asg}/start`, {})])
assert.equal(att, same)
let v = await s1.get(`/attempts/${att}`)
assert.equal(v.questions.length, 3)
assert(!JSON.stringify(v).includes('BIMAT') && v.questions.every((q) => !('answer' in q)))
await s2.get(`/attempts/${att}`, 404)
await t1.get(`/teacher/attempts/${att}`, 404)
step('học sinh ngoài lớp không vào được; đang làm không lộ đáp án')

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
assert.equal(res.students.length, 2)
assert.equal(res.students[0].score, 8)
assert.equal(res.students[0].tab_leaves, 1)
assert.deepEqual(res.questions[0].picks, [0, 0, 1, 0])
await t2.get(`/assignments/${asg}`, 404)
await t2.get(`/teacher/attempts/${att}`, 404)
await t1.get(`/teacher/attempts/${att}`)
await t1.post(`/exams/${exam}/questions`, { ...base, kind: 'short', stem: 'S', answer: '1' }, 409)
await t1.del(`/exams/${exam}`, 409)
const fix = await t1.put(`/exams/${exam}/questions/${q2}`, { ...base, kind: 'tf', stem: 'T', options: opts, answer: [true, false, true, true], points: 4 })
assert.equal(fix.regraded, 1)
assert.equal((await s1.get(`/attempts/${att}`)).score, 10)
step('xem lại, thống kê, sửa đáp án tự chấm lại')

const me = await s1.get('/student/stats')
assert.equal(me.streak, 1)
assert.equal(me.attempts, 1)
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
assert.equal((await t2.post(`/exams/${(await t2.post('/exams', { title: 'x', grade: 12 })).id}/from-bank`, { ids: [mine.id] })).added, 0)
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
  const { id } = await t1.post('/ai/exams', { prompt: '3 câu đạo hàm lớp 11' })
  await t2.get(`/ai/jobs/${id}`, 404)
  const j = await wait(t1, id)
  assert.equal(j.status, 'done', j.error)
  const e = await t1.get(`/exams/${j.exam_id}`)
  assert(e.questions.length > 0 && e.status === 'draft')
  console.log('    cờ kiểm tra:', e.questions.map((q) => q.review_flag))
  await t1.post('/ai/question', { instruction: 'một câu đạo hàm', grade: 11 })
  const chat = await s1.post(`/attempts/${att}/questions/${q1}/chat`, { message: 'Giải thích giúp mình' })
  assert(chat.includes('"done":true'), chat)
  assert.equal((await s1.get(`/attempts/${att}/questions/${q1}/chat`)).length, 2)
  await s2.post(`/attempts/${att}/questions/${q1}/chat`, { message: 'xem trộm' }, 404)
  step('AI tạo đề, soạn một câu, giải thích')
}
await s1.put('/me/password', { current: 'Matkhau@123', next: 'Matkhau@moi1' })
await s1.get('/me')
await admin.put(`/admin/users/${s1id}`, { role: 'student', active: false })
await s1.get('/me', 401)
step('đổi mật khẩu, khóa tài khoản có hiệu lực ngay')
console.log('Tất cả đều đạt')
