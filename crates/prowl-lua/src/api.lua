-- The functions scripts use while Prowl runs (decision 0010), next to the ones in PRELUDE.
-- A function that needs the editor goes through prowl._call, which Rust sets while it runs a
-- script's command, event or timer, and while a plugin loads.

local function wrong(usage) error("usage: prowl." .. usage, 3) end

function prowl._call(name)
  return false, name .. ": works in a command, an event or a timer, not while init.lua loads"
end

-- domain, action, then each argument: its name and type ("?": may be left out).
prowl._args = {} -- for completion: `name: string, text: string?`
for _, f in ipairs {
  { "command", "run", "name", "string" },
  { "buffer", "new", "name", "string", "text", "string?" },
  { "buffer", "open", "path", "string" },
  { "buffer", "path" },
  { "buffer", "text" },
  { "buffer", "append", "text", "string" },
  { "palette", "open", "name", "string", "items", "table", "fn", "function" },
  { "status", "set", "name", "string", "text", "string?" },
  { "message", "show", "text", "string" },
  { "editor", "idle" },
  { "editor", "focused" },
} do
  local name, args, typed = f[1] .. "." .. f[2], {}, {}
  for i = 3, #f, 2 do args[#args + 1], typed[#typed + 1] = f[i], f[i] .. ": " .. f[i + 1] end
  prowl._args[name] = table.concat(typed, ", ")
  local usage = name .. "(" .. table.concat(args, ", ") .. ")"
  prowl[f[1]] = prowl[f[1]] or {}
  prowl[f[1]][f[2]] = function(...)
    for i = 1, #args do
      local v, want = (select(i, ...)), f[2 + 2 * i]
      local ok = type(v) == want:gsub("%?", "") or (v == nil and want:sub(-1) == "?")
      if not ok and not (want:find("string") and type(v) == "number") then wrong(usage) end
    end
    if name == "palette.open" then prowl.palette._fn = (select(3, ...)) end
    local ok, result = prowl._call(name, ...)
    if not ok then error(result, 2) end
    return result
  end
end

prowl.command._fns = {}
function prowl.command.set(name, fn) -- string, function
  if type(name) ~= "string" or type(fn) ~= "function" then wrong("command.set(name, fn)") end
  if not name:match("^[%w_]+%.[%w_]+$") then
    error("command.set: " .. name .. ": call it <domain>.<action>, like buffer.save", 2)
  end
  prowl.command._fns[name] = fn
end

local events = prowl._events -- EVENTS in plugin.rs
prowl._events = nil
prowl.event = { _fns = {} }
for _, name in ipairs(events) do prowl.event._fns[name] = {} end
function prowl.event.on(name, fn) -- string, function
  if type(name) ~= "string" or type(fn) ~= "function" then wrong("event.on(name, fn)") end
  local fns = prowl.event._fns[name]
  if not fns then error("event.on: no event " .. name .. " (" .. table.concat(events, ", ") .. ")", 2) end
  fns[#fns + 1] = fn
end

prowl.timer = { _fns = {} }
function prowl.timer.every(seconds, fn) -- number, function
  if type(seconds) ~= "number" or type(fn) ~= "function" then wrong("timer.every(seconds, fn)") end
  if not (seconds >= 0.1 and seconds < 1e9) then error("timer.every: at least 0.1 seconds", 2) end
  table.insert(prowl.timer._fns, { seconds, fn })
end

-- prowl.store: one file per name, a Lua table constructor (read back with no access to anything).
local function dump(v, indent)
  local t = type(v)
  if t == "string" then return (string.format("%q", v):gsub("\\\n", "\\n")) end
  if t == "boolean" then return tostring(v) end
  if math.type(v) == "integer" then return tostring(v) end
  if t == "number" and v == v and v ~= math.huge and v ~= -math.huge then return string.format("%.17g", v) end
  if t ~= "table" then error("store.set: cannot keep " .. (t == "number" and "nan or inf" or "a " .. t), 0) end
  local keys, lines = {}, {}
  for k in pairs(v) do keys[#keys + 1] = k end
  table.sort(keys, function(a, b)
    if type(a) == type(b) and (type(a) == "string" or type(a) == "number") then return a < b end
    return type(a) < type(b)
  end)
  for _, k in ipairs(keys) do
    lines[#lines + 1] = indent .. "  [" .. dump(k, indent) .. "] = " .. dump(v[k], indent .. "  ") .. ",\n"
  end
  return "{\n" .. table.concat(lines) .. indent .. "}"
end

local read, write = prowl._read, prowl._write
prowl._read, prowl._write = nil, nil
prowl.store = {}
function prowl.store.get(name) -- string
  if type(name) ~= "string" then wrong("store.get(name)") end
  local ok, text = read(name)
  if not ok then error("store.get: " .. text, 2) end
  if not text then return nil end
  local chunk, err = load("return " .. text, "=" .. name, "t", {})
  local fine, value = pcall(chunk or error, err)
  if not fine then error("store.get: " .. name .. " is damaged: " .. tostring(value), 2) end
  return value
end
function prowl.store.set(name, value) -- string, any
  if type(name) ~= "string" then wrong("store.set(name, value)") end
  local fine, text = pcall(dump, value, "")
  if value == nil then text = nil elseif not fine then error(text, 2) end
  local ok, err = write(name, text)
  if not ok then error("store.set: " .. err, 2) end
end

-- Once a script has loaded, what it set up stands: Rust read it.
function prowl._loaded()
  for domain, action in pairs { command = "set", event = "on", timer = "every", keymap = "set", option = "set", cc = "set", theme = "set", language = "set" } do
    prowl[domain][action] = function() error(domain .. "." .. action .. ": only while the script loads, not in a command, event or timer", 2) end
  end
  prowl.keymap.del = prowl.keymap.set
end
