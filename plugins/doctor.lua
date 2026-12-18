-- The psychotherapist: talk, Enter answers
--
-- After Emacs's M-x doctor. Say what is on your mind.
-- doctor.open starts a session; Enter in it runs doctor.answer.

-- Each list is used in turn, so the doctor does not repeat itself at once.
local at = {}
local function pick(list)
  at[list] = (at[list] or math.random(0, #list - 1)) % #list + 1
  return list[at[list]]
end

-- "i love my cat" said back: "you love your cat".
local other = {
  i = "you", me = "you", my = "your", mine = "yours", myself = "yourself", am = "are",
  ["i'm"] = "you are", ["i've"] = "you have", ["i'll"] = "you will", ["i'd"] = "you would",
  you = "I", your = "my", yours = "mine", yourself = "myself",
  ["you're"] = "I am", ["you've"] = "I have", ["you'll"] = "I will",
}
local function reflect(s)
  return (s:gsub("[%w']+", function(w) return other[w] end):gsub("^%s+", ""):gsub("%s+$", ""))
end

-- What to look for, as whole words ("*" keeps the rest of the sentence for %s), then the
-- answers. The first line that fits wins.
local rules = {
  { { "suicide", "suicidal", "kill myself", "end my life" },
    "I am only a small program, and this deserves a real person. Please call your local emergency number or a crisis line, or someone you trust, right now." },
  { { "bye", "goodbye", "see you", "quit" },
    "My secretary will send you a bill.", "Bye bye.", "OK, talk to you some other time.", "Ciao." },
  { { "hello", "hi", "hey", "howdy" },
    "How do you do? What brings you here?", "Hello. Please describe your problems.", "Hi there. How have you been feeling?" },
  { { "mother", "father", "mom", "dad", "parents", "sister", "brother", "family", "wife", "husband" },
    "Tell me more about your family.", "You seem to dwell on your family.", "Are you hung up on your family?", "How do you get along with them?" },
  { { "emacs", "vim", "neovim", "vscode", "prowl" },
    "Is it the editor that troubles you, or the hours you spend in it?", "Do you often feel strongly about editors?", "What would happen if you closed it for a day?" },
  { { "compiler", "compile", "borrow checker", "segfault", "bug", "bugs", "code", "rust", "lua" },
    "Do machines worry you?", "Do you blame the program, or yourself?", "What do you think the machine is trying to tell you?" },
  { { "dream *", "dreamt *", "dreamed *", "nightmare *" },
    "What does that dream suggest to you?", "Do you dream often?", "Who else is in your dreams?" },
  { { "i am afraid of *", "i'm afraid of *", "i am scared of *", "i'm scared of *", "i fear *" },
    "When did you first feel afraid of %s?", "Why do you say you are afraid of %s?", "You seem terrified by %s." },
  { { "i hate *", "i can't stand *" },
    "Why do you hate %s?", "What did %s ever do to you?", "Is it good for you to hate %s?" },
  { { "i love *", "i like *" },
    "What do you love most about %s?", "Does %s love you back?", "When did you first feel that way about %s?" },
  { { "i want *", "i need *", "i wish *" },
    "What would it mean to you to get %s?", "Why should you get %s?", "Are you obsessed with %s?", "Suppose you never got %s. Then what?" },
  { { "i feel *", "i am *", "i'm *" },
    "How long have you been %s?", "What causes you to be %s?", "Do you enjoy being %s?", "Are you %s often?" },
  { { "i can't *", "i cannot *" },
    "What stops you? Have you tried to %s?", "Perhaps you could %s if you stopped trying so hard.", "What would happen if you could %s?" },
  { { "are you *", "you are *", "you're *" },
    "Would it please you if I were %s?", "We were discussing you, not me.", "What makes you think I am %s?" },
  { { "can you *", "could you *" },
    "Of course I can.", "Why should I?", "I could, but I don't think it would be a wise thing to do.", "Maybe I can, maybe I can't..." },
  { { "because *" },
    "Is that the real reason?", "Does that explain anything else?", "What other reasons come to mind?" },
  { { "why *" },
    "Why do you think?", "Does that question interest you?", "What answer would please you most?" },
  { { "always", "never", "everybody", "everyone", "nobody" },
    "Can you think of a specific example?", "Really, every time?", "Who in particular do you have in mind?" },
  { { "work", "job", "boss", "school", "exam", "deadline" },
    "How do you feel about the people there?", "Do you feel under pressure?", "Would you rather be doing something else?" },
  { { "sorry" }, "Please don't apologize.", "What feelings do you have when you apologize?" },
  { { "yes", "yeah", "sure" }, "You seem quite certain.", "I see. Go on.", "I understand." },
  { { "no", "nope" }, "Why not?", "You are being a bit negative.", "Are you saying no just to be negative?" },
}
local short = {
  "Can you elaborate on that?", "Please continue.", "Go on, don't be afraid.", "I need a little more detail please.",
  "You aren't being very talkative today!", "Is that all there is to it?", "Why must you respond so briefly?",
}
local long = {
  "Why do you say that?", "I see... and how does that make you feel?", "What makes you believe that?",
  "Does it have something to do with your childhood?", "Please go on.", "Tell me more.",
}

-- The text of `s` that "*" stands for ("" without one), or nil when `pattern` is not in it.
local function match(s, pattern)
  local words, rest = pattern:gsub(" %*$", "")
  local _, stop = (" " .. s .. " "):find(" " .. words .. " ", 1, true)
  if not stop then return nil end
  return rest == 1 and s:sub(stop) or ""
end

local earlier

local function answer(said)
  local s = said:lower():gsub("[^%w' ]", " "):gsub("%s+", " "):gsub("^ ", ""):gsub(" $", "")
  if s == "" then return "Please, say something." end
  for _, rule in ipairs(rules) do
    for _, pattern in ipairs(rule[1]) do
      local rest = match(s, pattern)
      if rest and not (pattern:find("*", 1, true) and rest:match("^%s*$")) then
        at[rule] = (at[rule] or 0) % (#rule - 1) + 1
        local what = reflect(rest)
        if rest ~= "" then earlier = what end
        return (rule[at[rule] + 1]:gsub("%%s", function() return what end))
      end
    end
  end
  if earlier and math.random(4) == 1 then
    local what = earlier
    earlier = nil
    return "Earlier you mentioned " .. what .. ". Tell me more about that."
  end
  local _, words = s:gsub("%S+", "")
  return pick(words < 4 and short or long)
end

prowl.command.set("doctor.open", function()
  earlier = nil
  prowl.buffer.new("doctor")
  prowl.buffer.append("I am the psychotherapist. Please, describe your problems. Press Enter when you are finished talking.\n\n")
  prowl.command.run("mode.insert")
end)

prowl.command.set("doctor.answer", function()
  local said = prowl.buffer.text():match("([^\n]*)$")
  prowl.buffer.append("\n\n" .. answer(said) .. "\n\n")
end)

prowl.keymap.set("doctor", "enter", "doctor.answer")
