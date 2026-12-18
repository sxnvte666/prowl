-- Hours on record, in all and per file
--
-- Like Steam's, of active time only.
-- The status line shows this file's time and the total. playtime.report lists every file (Enter
-- opens one), playtime.show tells today's and this session's time, playtime.forget drops a file.
-- Time counts while Prowl has the focus and you pressed a key or used the mouse in the last
-- two minutes. It is kept in ~/.local/state/prowl/store/playtime.lua and goes nowhere else.

local IDLE = 120 -- seconds without input after which time stops
local TICK = 5 -- seconds between looks
local SAVE = 60 -- seconds between saves

local saved = prowl.store.get("playtime") or { total = 0, since = os.time(), days = {}, files = {} }
-- Counted since the last save. Saving adds this to what is in the file by then, so two Prowls
-- at once both count.
local new = { total = 0, days = {}, files = {} }
local session, last = 0, os.time()

local function duration(s)
  s = math.floor(s)
  if s >= 3600 then return string.format("%dh %02dm", s // 3600, s % 3600 // 60) end
  return s >= 60 and (s // 60 .. "m") or (s .. "s")
end

local function short(path)
  local home = os.getenv("HOME")
  return home and path:sub(1, #home + 1) == home .. "/" and "~" .. path:sub(#home + 1) or path
end

local function file_time(path)
  return (saved.files[path] or { 0 })[1] + (new.files[path] or { 0 })[1]
end

local function total() return saved.total + new.total end

-- Time in the last `n` days, today included.
local function days(n)
  local from, sum = os.date("%Y-%m-%d", os.time() - (n - 1) * 86400), 0
  for _, t in ipairs { saved.days, new.days } do
    for day, s in pairs(t) do
      if day >= from then sum = sum + s end
    end
  end
  return sum
end

local function show()
  local path = prowl.buffer.path()
  local file = path and duration(file_time(path)) .. " · " or ""
  prowl.status.set("time", file .. "Σ " .. duration(total()))
end

local function count()
  local now = os.time()
  -- A laptop that slept did not play.
  local s = math.min(math.max(now - last, 0), 2 * TICK)
  last = now
  if s > 0 and prowl.editor.focused() and prowl.editor.idle() < IDLE then
    local day, path = os.date("%Y-%m-%d"), prowl.buffer.path()
    session, new.total = session + s, new.total + s
    new.days[day] = (new.days[day] or 0) + s
    if path then new.files[path] = { (new.files[path] or { 0 })[1] + s, now } end
  end
  show()
end

local function save()
  if new.total == 0 then return end
  local t = prowl.store.get("playtime") or saved
  t.total = t.total + new.total
  for day, s in pairs(new.days) do t.days[day] = (t.days[day] or 0) + s end
  for path, f in pairs(new.files) do t.files[path] = { (t.files[path] or { 0 })[1] + f[1], f[2] } end
  prowl.store.set("playtime", t)
  saved, new = t, { total = 0, days = {}, files = {} }
end

-- Every file with time, the most first, and a row for each.
local function report()
  local paths, rows = {}, {}
  for _, t in ipairs { saved.files, new.files } do
    for path in pairs(t) do
      if not rows[path] then
        paths[#paths + 1], rows[path] = path, true
      end
    end
  end
  table.sort(paths, function(a, b)
    local x, y = file_time(a), file_time(b)
    return x > y or (x == y and a < b)
  end)
  for i, path in ipairs(paths) do
    local at = (new.files[path] or saved.files[path])[2]
    rows[i] = string.format("%9s   %s   %s", duration(file_time(path)), os.date("%Y-%m-%d %H:%M", at), short(path))
  end
  return paths, { table.unpack(rows, 1, #paths) }
end

prowl.timer.every(TICK, count)
prowl.timer.every(SAVE, save)
prowl.event.on("buffer.open", show)
prowl.event.on("editor.quit", function()
  count()
  save()
end)

prowl.command.set("playtime.show", function()
  prowl.message.show(string.format("%s on record since %s · today %s · two weeks %s · this session %s",
    duration(total()), os.date("%Y-%m-%d", saved.since), duration(days(1)), duration(days(14)), duration(session)))
end)

prowl.command.set("playtime.report", function()
  local paths, rows = report()
  prowl.palette.open("playtime · " .. duration(total()) .. " on record ·", rows, function(_, i) prowl.buffer.open(paths[i]) end)
end)

prowl.command.set("playtime.forget", function()
  local paths, rows = report()
  prowl.palette.open("forget the time of", rows, function(_, i)
    save()
    saved.files[paths[i]] = nil
    prowl.store.set("playtime", saved)
    show()
    prowl.message.show("forgot " .. short(paths[i]))
  end)
end)

show()
