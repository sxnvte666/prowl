-- The psychotherapist: talk, Enter answers
--
-- A port of doctor.el of GNU Emacs 31.1 (M-x doctor): its answers, word lists and grammar.
-- doctor.open starts a session; Enter in it runs doctor.answer.
--
-- Copyright (C) 1985-2026 Free Software Foundation, Inc.
--
-- This file is free software: you can redistribute it and/or modify it under the terms of the
-- GNU General Public License as published by the Free Software Foundation, either version 3 of
-- the License, or (at your option) any later version. It is distributed in the hope that it will
-- be useful, but WITHOUT ANY WARRANTY; see <https://www.gnu.org/licenses/>.
--
-- Changed from the original: Enter answers once instead of twice; when the doctor needs a word
-- ("want to what ?") the next line gives it; "rape" is no word about sex; "craves" works.

-- A sentence is a list of words, lower case.
local function split(s)
  local t = {}
  for w in s:gmatch("%S+") do t[#t + 1] = w end
  return t
end

local function set_of(list)
  local set = {}
  for _, x in ipairs(list) do set[x] = true end
  return set
end

local function words(s) return set_of(split(s)) end

-- The answers, each list used in turn. "$name" is the next of list `name`, "=name" what the
-- variable of that name holds, every other word is itself.
local function lists()
  return {
    where_out = { "huh", "remem", "rthing" },
    inter = {
      "well,",
      { "hmmm", "... so," },
      "so",
      "...and",
      "then",
    },
    continue = {
      "continue",
      "proceed",
      "go on",
      "keep going",
    },
    relation = {
      "your relationship with",
      "something you remember about",
      "your feelings toward",
      "some experiences you have had with",
      "how you feel about",
    },
    fears = {
      "$whysay you are $afraidof =feared ?",
      "you seem terrified by =feared .",
      "when did you first feel $afraidof =feared ?",
    },
    sure = {
      "sure",
      "positive",
      "certain",
      "absolutely sure",
    },
    afraidof = {
      "afraid of",
      "frightened by",
      "scared of",
    },
    areyou = {
      "are you",
      "have you been",
      "have you been",
    },
    isrelated = {
      "has something to do with",
      "is related to",
      "could be the reason for",
      "is caused by",
      "is because of",
    },
    arerelated = {
      "have something to do with",
      "are related to",
      "could have caused",
      "could be the reason for",
      "are caused by",
      "are because of",
    },
    moods = {
      "$areyou =found often ?",
      "what causes you to be =found ?",
      "$whysay you are =found ?",
    },
    maybe = {
      "maybe",
      "perhaps",
      "possibly",
    },
    whatwhen = {
      "what happened when",
      "what would happen if",
    },
    hello = {
      "how do you do ?",
      "hello .",
      "howdy!",
      "hello .",
      "hi .",
      "hi there .",
    },
    drnk = {
      "do you drink a lot of =found ?",
      "do you get drunk often ?",
      "$describe your drinking habits .",
    },
    drugs = {
      "do you use =found often ?",
      "$areyou addicted to =found ?",
      "do you realize that drugs can be very harmful ?",
      "$maybe you should try to quit using =found .",
    },
    whywant = {
      "$whysay =subj might $want =obj ?",
      "how does it feel to want ?",
      "why should =subj get =obj ?",
      "when did =subj first $want =obj ?",
      "$areyou obsessed with =obj ?",
      "why should i give =obj to =subj ?",
      "have you ever gotten =obj ?",
    },
    want = {
      "want",
      "desire",
      "wish",
      "want",
      "hope",
    },
    shortlst = {
      "can you elaborate on that ?",
      "$please continue .",
      "go on, don't be afraid .",
      "i need a little more detail please .",
      "you're being a bit brief, $please go into detail .",
      "can you be more explicit ?",
      "and ?",
      "$please go into more detail ?",
      "you aren't being very talkative today!",
      "is that all there is to it ?",
      "why must you respond so briefly ?",
    },
    famlst = {
      "tell me $something about =owner family .",
      "you seem to dwell on =owner family .",
      "$areyou hung up on =owner family ?",
    },
    huhlst = {
      "$whysay =sent ?",
      "is it because of $things that you say =sent ?",
    },
    longhuhlst = {
      "$whysay that ?",
      "i don't understand .",
      "$thlst",
      "$areyou $afraidof that ?",
    },
    feelings_about = {
      "feelings about",
      "apprehensions toward",
      "thoughts on",
      "emotions toward",
    },
    random_adjective = {
      "vivid",
      "emotionally stimulating",
      "exciting",
      "boring",
      "interesting",
      "recent",
      "random",
      "unusual",
      "shocking",
      "embarrassing",
    },
    whysay = {
      "why do you say",
      "what makes you believe",
      "are you sure that",
      "do you really think",
      "what makes you think",
    },
    isee = {
      "i see ...",
      "yes,",
      "i understand .",
      "oh .",
    },
    please = {
      "please,",
      "i would appreciate it if you would",
      "perhaps you could",
      "please,",
      "would you please",
      "why don't you",
      "could you",
    },
    bye = {
      "my secretary will send you a bill .",
      "bye bye .",
      "see ya .",
      "ok, talk to you some other time .",
      "talk to you later .",
      "ok, have fun .",
      "ciao .",
    },
    something = {
      "something",
      "more",
      "how you feel",
    },
    thing = {
      "your life",
      "your sex life",
    },
    things = {
      "your plans",
      "the people you hang around with",
      "problems at school",
      "any hobbies you have",
      "hangups you have",
      "your inhibitions",
      "some problems in your childhood",
      "some problems at home",
    },
    describe = {
      "describe",
      "tell me about",
      "talk about",
      "discuss",
      "tell me more about",
      "elaborate on",
    },
    ibelieve = {
      "i believe",
      "i think",
      "i have a feeling",
      "it seems to me that",
      "it looks like",
    },
    problems = {
      "problems",
      "inhibitions",
      "hangups",
      "difficulties",
      "anxieties",
      "frustrations",
    },
    bother = {
      "does it bother you that",
      "are you annoyed that",
      "did you ever regret",
      "are you sorry",
      "are you satisfied with the fact that",
    },
    machlst = {
      "you have your mind on =found , it seems .",
      "you think too much about =found .",
      "you should try taking your mind off of =found .",
      "are you a computer hacker ?",
    },
    qlist = {
      "what do you think ?",
      "i'll ask the questions, if you don't mind!",
      "i could ask the same thing myself .",
      "$please allow me to do the questioning .",
      "i have asked myself that question many times .",
      "$please try to answer that question yourself .",
    },
    foullst = {
      "$please watch your tongue!",
      "$please avoid such unwholesome thoughts .",
      "$please get your mind out of the gutter .",
      "such lewdness is not appreciated .",
    },
    deathlst = {
      "this is not a healthy way of thinking .",
      "$bother you, too, may die someday ?",
      "i am worried by your obsession with this topic!",
      "did you watch a lot of crime and violence on television as a child ?",
    },
    sexlst = {
      "$areyou $afraidof sex ?",
      "$describe $something about your sexual history .",
      "$please $describe your sex life ...",
      "$describe your $feelings_about your sexual partner .",
      "$describe your most $random_adjective sexual experience .",
      "$areyou satisfied with =lover ... ?",
    },
    neglst = {
      "why not ?",
      "$bother i ask that ?",
      "why not ?",
      "why not ?",
      "how come ?",
      "$bother i ask that ?",
    },
    beclst = {
      "is it because =sent that you came to me ?",
      "$bother =sent ?",
      "when did you first know that =sent ?",
      "is the fact that =sent the real reason ?",
      "does the fact that =sent explain anything else ?",
      "$areyou $sure =sent ?",
    },
    shortbeclst = {
      "$bother i ask you that ?",
      "that's not much of an answer!",
      "$inter why won't you talk about it ?",
      "speak up!",
      "$areyou $afraidof talking about it ?",
      "don't be $afraidof elaborating .",
      "$please go into more detail .",
    },
    thlst = {
      "$maybe $thing $isrelated this .",
      "$maybe $things $arerelated this .",
      "is it because of $things that you are going through all this ?",
      "how do you reconcile $things ?",
      "$maybe this $isrelated $things ?",
    },
    remlst = {
      "earlier you said $history ?",
      "you mentioned that $history ?",
      "$whysay $history ?",
    },
    toklst = {
      "is this how you relax ?",
      "how long have you been smoking grass ?",
      "$areyou $afraidof of being drawn to using harder stuff ?",
    },
    states = {
      "do you get =found often ?",
      "do you enjoy being =found ?",
      "what makes you =found ?",
      "how often $areyou =found ?",
      "when were you last =found ?",
    },
    stallmanlst = {
      "$describe your $feelings_about him .",
      "$areyou a friend of Stallman ?",
      "$bother Stallman is $random_adjective ?",
      "$ibelieve you are $afraidof him .",
    },
    schoollst = {
      "$describe your =found .",
      "$bother your grades could $improve ?",
      "$areyou $afraidof =found ?",
      "$maybe this $isrelated to your attitude .",
      "$areyou absent often ?",
      "$maybe you should study $something .",
    },
    improve = {
      "improve",
      "be better",
      "be improved",
      "be higher",
    },
    elizalst = {
      "$areyou $sure ?",
      "$ibelieve you have $problems with =found .",
      "$whysay =sent ?",
    },
    sportslst = {
      "tell me $something about =found .",
      "$describe $relation =found .",
      "do you find =found $random_adjective ?",
    },
    mathlst = {
      "$describe $something about math .",
      "$maybe your $problems $arerelated =found .",
      "i don't know much =found , but $continue anyway .",
    },
    zippylst = {
      "$areyou Zippy ?",
      "$ibelieve you have some serious $problems .",
      "$bother you are a pinhead ?",
    },
    chatlst = {
      "$maybe we could chat .",
      "$please $describe $something about chat mode .",
      "$bother our discussion is so $random_adjective ?",
    },
    abuselst = {
      "$please try to be less abusive .",
      "$describe why you call me =found .",
      "i've had enough of you!",
    },
    repetitive_shortness = {
      "0",
      ".",
      "0",
    },
  }
end

local greetings = set_of {
  "how are you",
  "hows it going",
  "hows it going eh",
  "how's it going",
  "how's it going eh",
  "how goes it",
  "whats up",
  "whats new",
  "what's up",
  "what's new",
  "howre you",
  "how're you",
  "how's everything",
  "how is everything",
  "how do you do",
  "how's it hanging",
  "que pasa",
  "how are you doing",
  "what do you say",
}

local abusewords = words [[
  boring bozo clown clumsy cretin dumb dummy fool foolish gnerd gnurd idiot jerk lose loser louse
  lousy luse luser moron nerd nurd oaf oafish reek stink stupid tool toolish twit
]]

-- First person for second and back, and contractions taken apart.
local replacements = {
  ["i"] = "you",
  ["my"] = "your",
  ["me"] = "you",
  ["you"] = "me",
  ["your"] = "my",
  ["mine"] = "yours",
  ["yours"] = "mine",
  ["our"] = "your",
  ["ours"] = "yours",
  ["we"] = "you",
  ["dunno"] = "do not know",
  ["ya"] = "i",
  ["aint"] = "am not",
  ["wanna"] = "want to",
  ["gimme"] = "give me",
  ["gotta"] = "have to",
  ["gonna"] = "going to",
  ["never"] = "not ever",
  ["doesn't"] = "does not",
  ["don't"] = "do not",
  ["aren't"] = "are not",
  ["isn't"] = "is not",
  ["won't"] = "will not",
  ["can't"] = "cannot",
  ["haven't"] = "have not",
  ["i'm"] = "you are",
  ["ourselves"] = "yourselves",
  ["myself"] = "yourself",
  ["yourself"] = "myself",
  ["you're"] = "i am",
  ["you've"] = "i have",
  ["i've"] = "you have",
  ["i'll"] = "you will",
  ["you'll"] = "i shall",
  ["i'd"] = "you would",
  ["you'd"] = "i would",
  ["here"] = "there",
  ["please"] = "",
  ["eh"] = "",
  ["oh"] = "",
  ["shouldn't"] = "should not",
  ["wouldn't"] = "would not",
  ["hasn't"] = "has not",
}

local typos = {
  theyll = "they will",
  theyre = "they are",
  hes = "he is",
  he7s = "he is",
  im = "you are",
  i7m = "you are",
  isa = "is a",
  thier = "their",
  dont = "do not",
  don7t = "do not",
  you7re = "i am",
  you7ve = "i have",
  you7ll = "i will",
}

-- Words that get the same answers.
local meanings = {
  howdy = [[
    howdy hi greetings hello
  ]],
  mach = [[
    tops20 tops-20 tops pdp11 computer unix machine computers machines pdp11s foo foobar multics
    macsyma teletype la36 vt52 zork trek startrek advent pdp dec commodore vic bbs modem baud
    macintosh vax vms ibm pc gnu linux llm
  ]],
  foul = [[
    bitching shit bastard damn damned hell suck sucking sux ass whore bitch asshole shrink
  ]],
  toke = [[
    pot grass weed marijuana acapulco columbian tokin joint toke toking tokin' toked roach
  ]],
  drug = [[
    pills dope acid lsd speed heroin hash cocaine uppers downers opium valium
  ]],
  loves = [[
    loves
  ]],
  love = [[
    love loved
  ]],
  hates = [[
    hates dislikes
  ]],
  hate = [[
    hate hated dislike
  ]],
  state = [[
    stoned drunk drunken high horny blasted happy paranoid
  ]],
  desire = [[
    wish wishes want desire like hope hopes desires wants likes needs need crave craves
  ]],
  mood = [[
    frustrated depressed annoyed upset unhappy excited worried lonely angry mad pissed jealous
  ]],
  fear = [[
    afraid terrified fear scared frightened panic phobia phobias
  ]],
  sexnoun = [[
    virginity virgins virgin cock cocks dick dicks cunt cunts prostitute condom sex
  ]],
  family = [[
    wife family brothers sisters parent parents brother sister father mother husband siblings
    grandmother grandfather maternal paternal cousin aunt uncle niece nephew
  ]],
  death = [[
    stab murder murders suicide suicides kill kills killing die dies died dead death deaths
  ]],
  symptoms = [[
    pain ache fever sore aching stomachache headache hurts disease virus vomit vomiting barf
    toothache hurt nausea cough
  ]],
  alcohol = [[
    rum gin vodka alcohol bourbon beer wine whiskey scotch tequila martini
  ]],
  sexverb = [[
    fuck fucked screw screwing fucking kiss kissing kisses screws fucks
  ]],
  conj = [[
    because but however besides anyway that except why how
  ]],
  when = [[
    until when whenever while since
  ]],
  rms = [[
    rms stallman
  ]],
  school = [[
    school schools skool grade grades teacher teachers classes professor prof profs professors mit
    university college homework
  ]],
  eliza = [[
    emacs eliza liza elisa weizenbaum doktor
  ]],
  sports = [[
    athletics baseball basketball football frisbee gym gymnastics hockey lacrosse soccer softball
    sports swimming swim tennis volleyball
  ]],
  math = [[
    math mathematics mathematical theorem axiom lemma algebra algebraic trig trigonometry
    trigonometric geometry geometric calculus arithmetic topology
  ]],
  zippy = [[
    zippy pinhead
  ]],
  chat = [[
    chat
  ]],
}

local verbs = words [[
  abort aborted aborts ask asked asks am applied applies apply are associate associated ate be
  became become becomes becoming been being believe believed believes bit bite bites bore bored
  bores boring bought buy buys buying call called calling calls came can caught catch come contract
  contracted contracts control controlled controls could croak croaks croaked cut cuts dare dared
  define defines dial dialed dials did die died dies dislike disliked dislikes do does drank drink
  drinks drinking drive drives driving drove dying eat eating eats expand expanded expands expect
  expected expects expel expels expelled explain explained explains fart farts feel feels felt fight
  fights find finds finding forget forgets forgot fought found fuck fucked fucking fucks gave get
  gets getting give gives go goes going gone got gotten had harm harms has hate hated hates have
  having hear heard hears hearing help helped helping helps hit hits hope hoped hopes hurt hurts
  implies imply is join joined joins jump jumped jumps keep keeping keeps kept kill killed killing
  kills kiss kissed kisses kissing knew know knows laid lay lays let lets lie lied lies like liked
  likes liking listen listens login look looked looking looks lose losing lost love loved loves
  loving luse lusing lust lusts made make makes making may mean means meant might move moved moves
  moving must need needed needs order ordered orders ought paid pay pays pick picked picking picks
  placed placing prefer prefers put puts ran rape raped rapes read reading reads recall receive
  received receives refer refered referred refers relate related relates remember remembered
  remembers romp romped romps run running runs said sang sat saw say says screw screwed screwing
  screws scrod see sees seem seemed seems seen sell selling sells send sendind sends sent shall
  shoot shot should sing sings sit sits sitting sold studied study take takes taking talk talked
  talking talks tell tells telling think thinks thought told took tooled touch touched touches
  touching transfer transferred transfers transmit transmits transmitted type types typing walk
  walked walking walks want wanted wants was watch watched watching went were will wish would work
  worked works write writes writing wrote use used uses using
]]
local pronouns = words [[
  i me mine myself we us ours ourselves ourself you yours yourself yourselves he him himself she
  hers herself it that those this these things thing they them themselves theirs anybody everybody
  somebody anyone everyone someone anything something everything
]]
local numbers = words [[
  one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen
  seventeen eighteen nineteen twenty thirty forty fifty sixty seventy eighty ninety hundred thousand
  million billion half quarter first second third fourth fifth sixth seventh eighth ninth tenth
]]
local colors = words [[
  beige black blue brown crimson gray grey green orange pink purple red tan tawny violet white
  yellow
]]
local sizes = words [[
  big large tall fat wide thick small petite short thin skinny
]]
local possessives = words [[
  my your his her our their
]]
local modifiers = words [[
  all also always amusing any anyway associated awesome bad beautiful best better but certain clear
  ever every fantastic fun funny good great grody gross however if ignorant less linked losing
  lusing many more much never nice obnoxious often poor pretty real related rich similar some stupid
  super superb terrible terrific too total tubular ugly very
]]
local prepositions = words [[
  about above after around as at before beneath behind beside between by for from in inside into
  like near next of on onto over same through thru to toward towards under underneath with without
]]

local meaning = {}
for what, list in pairs(meanings) do
  for _, w in ipairs(split(list)) do meaning[w] = what end
end

-- The session: `l` its lists, then what the last sentence was about and what was said before.
local l, v, said, flags, count, short_at, short_run
local function start()
  l = lists()
  l.history = {}
  v = { lover = "your partner" } -- found, owner, subj, verb, obj, object, feared, sent, bak
  flags, count, short_at, short_run = {}, 0, 0, 0
end

-- Small words about words.

local function index(sent, word)
  for i, w in ipairs(sent) do
    if w == word then return i end
  end
end

local function from(sent, i) return { table.unpack(sent, i) } end

local function modifier(w)
  return numbers[w] or colors[w] or sizes[w] or possessives[w] or modifiers[w] or w == "the" or w == "a" or w == "an"
    or (#w >= 2 and w:sub(-2) == "ly" and w ~= "family" and w ~= "fly" and w ~= "jelly" and w ~= "rally")
end

local function noun(w)
  if not w then return true end
  return pronouns[w] or not (verbs[w] or w == "not" or prepositions[w] or modifier(w))
end

local function plural(w)
  if w:sub(-2) == "ss" then return w .. "es" end
  if w:sub(-1) == "s" then return w end
  if w:sub(-1) == "y" then return w:sub(1, -2) .. "ies" end
  return w .. "s"
end

-- Sentences: persons swapped, verbs made to fit them, long ones cut.

local function replace(sent, list)
  local t = {}
  for _, w in ipairs(sent) do
    for _, r in ipairs(list[w] and split(list[w]) or { w }) do t[#t + 1] = r end
  end
  return t
end

local you_verbs = { am = "are", be = "are", been = "are", is = "are", has = "have", was = "were" }
local i_verbs = { are = "am", is = "am", be = "am", been = "am", were = "was", has = "have" }

local function agree(sent)
  local i = 1
  while i <= #sent do
    local w, after = sent[i], sent[i + 1]
    if w == "me" and verbs[after] then
      sent[i] = "i" -- and once more, as "i"
    else
      if w == "you" then
        if after then sent[i + 1] = you_verbs[after] or after end
      elseif w == "i" then
        if after then sent[i + 1] = i_verbs[after] or after end
      elseif verbs[w] and after == "i" and not verbs[sent[i + 2]] then
        sent[i + 1] = "me"
      elseif w == "a" and (after or ""):find("^[aeiou]") then
        sent[i] = "an"
      elseif w == "an" and not (after or ""):find("^[aeiou]") then
        sent[i] = "a"
      end
      i = i + 1
    end
  end
  return sent
end

local first_words = {
  me = "i", him = "he", her = "she", them = "they", okay = "", well = "", sigh = "", hmm = "", hmmm = "",
  hmmmm = "", hmmmmm = "", gee = "", sure = "", great = "", oh = "", fine = "", ok = "", no = "",
}

local function fixup(sent)
  local t = replace({ sent[1] }, first_words)
  for i = 2, #sent do t[#t + 1] = sent[i] end
  return agree(t)
end

local function shorten(sent)
  for _, w in ipairs(split("because but however besides anyway until while that except why how")) do
    local i = index(sent, w)
    if i and #sent - i + 1 > 3 then return fixup(from(sent, i)) end
  end
  return sent
end

-- Answers.

local function pick(name)
  local x = table.remove(l[name], 1)
  table.insert(l[name], x)
  return x
end

-- The words of `x`: a template, or a list as it is.
local function expand(x, out)
  out = out or {}
  if type(x) == "table" then
    for _, w in ipairs(x) do out[#out + 1] = w end
    return out
  end
  for _, w in ipairs(split(x)) do
    local kind, name = w:match("^([$=])([%a_]+)$")
    if kind == "$" then
      expand(pick(name), out)
    elseif kind == "=" then
      local value = v[name]
      for _, p in ipairs(type(value) == "table" and value or { value }) do out[#out + 1] = p end
    else
      out[#out + 1] = w
    end
  end
  return out
end

local function say(x)
  local line, upper = "", true
  if type(x) == "string" then x = table.concat(agree(split(x)), " ") end
  for i, w in ipairs(expand(x)) do
    if w == "i" then w = "I" end
    if upper then
      w = w:gsub("[%w'\128-\255]+", function(p) return p:sub(1, 1):upper() .. p:sub(2):lower() end)
      if i > 1 then line = line .. " " end
    end
    line = line .. ((i == 1 or w:find("^[.,;:?! ]")) and "" or " ") .. w
    upper = w:find("[.?!]$") ~= nil
  end
  said[#said + 1] = line
end

-- Grammar: who does what to whom.

-- Asks for the word that is missing after `x`; the next line is the answer.
local function ask(x)
  while true do
    for _, w in ipairs(coroutine.yield(x .. " what ?")) do
      if noun(w) then return w end
      if verbs[w] then return x .. " " .. w end
    end
  end
end

-- What comes first in `sent` as a noun with its words ("this old cat"); its noun is v.object.
local function get_noun(sent)
  local w = sent[1]
  if not w then
    v.object = "something"
    return v.object
  end
  if #sent == 1 then
    v.object = w
    if not noun(w) then v.object = ask(w) end
    return v.object
  end
  local rest = from(sent, 2)
  if w == "to" then return "to " .. get_noun(rest) end
  if prepositions[w] then return get_noun(rest) end
  if not noun(w) then return (({ a = "this", some = "this", one = "that" })[w] or w) .. " " .. get_noun(rest) end
  v.object = w
  return w .. " " .. get_noun(rest)
end

local function remember(words_said) table.insert(l.history, words_said) end
local function forget() table.remove(l.history) end

-- Subject, verb and object around the word `key`, the subject at least `type` words before it.
local function parse(sent, key, type, mem)
  local i = (index(sent, key) or #sent + 1) - type
  while i > 0 and not noun(sent[i]) do i = i - 1 end
  local rest
  if i > 0 then
    v.subj, rest = sent[i], from(sent, i + 1)
  else
    v.subj = "you"
  end
  if not rest or #rest == 0 then rest, mem = sent, false end
  i = 1
  while not verbs[rest[i]] and rest[i + 1] do i = i + 1 end
  v.verb = rest[i]
  v.obj = get_noun(from(rest, i + 1))
  if v.object == "i" then
    v.object = "me"
  elseif v.subj == "me" then
    v.subj = "i"
  end
  if mem then remember { v.subj, v.verb, v.obj } end
end

-- "a vax is like a computer": from now on a vax is one.
local function define(sent)
  for _, w in ipairs(split("means applies mean refers refer related similar defined associated linked like same")) do
    if index(sent, w) then
      v.found = w
      parse(sent, w, 1, false)
      if noun(v.subj) and not pronouns[v.subj] and meaning[v.object] then meaning[v.subj] = meaning[v.object] end
      return
    end
  end
  v.found = nil
end

-- What each meaning is answered with.

local go = {}
local function whatever() go[pick("where_out")]() end

function go.huh() say(pick(#v.sent < 9 and "huhlst" or "longhuhlst")) end
function go.rthing() say(pick("thlst")) end
function go.remem()
  if #l.history == 0 then return go.huh() end
  say(pick("remlst"))
end

function go.short()
  short_run = short_at == count - 1 and short_run + 1 or 1
  short_at = count
  local s = table.concat(v.sent, " ")
  if short_run > 6 then
    if flags.mad then return say("i give up . you need a lesson in creative writing ...") end
    flags.mad = true
    say("$areyou just trying to see what kind of things i have in my vocabulary ? please try to carry on a reasonable conversation!")
  elseif s == "yes" then
    say("$isee $inter $whysay this is so ?")
  else
    say(pick(s == "because" and "shortbeclst" or s == "no" and "neglst" or "shortlst"))
  end
end

function go.howdy()
  if not flags.howdy then
    flags.howdy = true
    return say("$hello what brings you to see me ?")
  end
  say("$ibelieve we've introduced ourselves already .")
  say("$please $describe $things .")
end

-- The sentence after the word found, or nil when there is too little of it.
local function after_found(least)
  local i = index(v.sent, v.found)
  if not i or #v.sent - i + 1 < least then return go.short() end
  v.sent = fixup(from(v.sent, i + 1))
  return v.sent
end

function go.when()
  if after_found(3) then say("$whatwhen =sent ?") end
end

function go.conj()
  if not after_found(4) then return end
  if v.sent[1] == "of" then
    say("are you $sure that is the real reason ?")
    table.insert(l.things, 1, from(v.sent, 2))
  else
    remember(v.sent)
    say(pick("beclst"))
  end
end

function go.desire()
  local i = index(v.sent, v.found)
  local after = v.sent[i + 1]
  if after == "a" or after == "an" then
    table.insert(v.sent, i + 1, "to")
    table.insert(v.sent, i + 2, "have")
  elseif after ~= "to" then
    return whatever()
  end
  parse(v.sent, v.found, 1, false)
  remember { v.subj, "would", "like", v.obj }
  say(pick("whywant"))
end

-- Says one of a list, and remembers "you <verb> <what was found>".
local function said_you(list, verb)
  return function()
    say(pick(list))
    remember { "you", verb, v.found }
  end
end
go.drug, go.state, go.mood = said_you("drugs", "used"), said_you("states", "were"), said_you("moods", "felt")

function go.fear()
  local i = index(v.sent, v.found)
  local w, rest = v.sent[i + 1], from(v.sent, i + 2)
  if prepositions[w] then
    v.feared = get_noun(rest)
  elseif w == "the" or w == "a" or w == "an" then
    v.feared = w .. " " .. get_noun(rest)
  else
    v.feared = "something"
  end
  say(pick("fears"))
  remember { "you", "were", "afraid", "of", v.feared }
end

local function svo() v.svo = { v.subj, v.verb, v.obj } end

function go.hates()
  parse(v.sent, v.found, 1, true)
  svo()
  say("$whysay =svo ?")
end

function go.hate()
  parse(v.sent, v.found, 1, true)
  svo()
  if index(v.sent, "not") then
    forget()
    go.huh()
  elseif v.subj == "you" then
    say("why do you =verb =obj ?")
  else
    say("$whysay =svo")
  end
end

function go.loves()
  parse(v.sent, v.found, 1, true)
  svo()
  say("$bother =svo ?")
end

function go.love()
  parse(v.sent, v.found, 1, true)
  svo()
  if index(v.sent, "not") then
    forget()
    go.huh()
  elseif index(v.sent, "to") then
    say("$whysay =svo ?")
  elseif v.subj == "you" then
    v.lover = v.obj
    say("$please $describe $relation =lover .")
  elseif v.subj == "i" then
    say("we were discussing you!")
  else
    forget()
    v.obj, v.verb = "someone", v.verb .. "s"
    svo()
    say("$bother =svo ?")
  end
end

function go.mach()
  v.found = plural(v.found)
  say(pick("machlst"))
end

function go.sexverb()
  say(pick((index(v.sent, "me") or index(v.sent, "myself") or index(v.sent, "i")) and "foullst" or "sexlst"))
end
go.sexnoun = go.sexverb

function go.death()
  local f = v.found
  if not flags.suicide and (f == "suicide" or (f == "kill" or f == "killing") and index(v.sent, "yourself")) then
    flags.suicide = true
    say("If you are really suicidal, you might want to contact the Samaritans via https://www.samaritans.org/how-we-can-help/contact-samaritan/ or find a Befrienders crisis center at https://www.befrienders.org/ or other crisis lines at https://en.wikipedia.org/wiki/List_of_suicide_crisis_lines")
    return say("$please $continue .")
  end
  say(pick("deathlst"))
end

function go.symptoms() say("$maybe you should consult a medical doctor; i am a psychotherapist .") end

function go.family()
  local before = v.sent[index(v.sent, v.found) - 1]
  v.owner = before and (possessives[before] or before:sub(-1) == "s") and before or "your"
  say(pick("famlst"))
end

-- One sentence the first time, a list after that.
local function once(flag, first, list)
  return function()
    say(flags[flag] and pick(list) or first)
    flags[flag] = true
  end
end
go.rms = once("rms", "do you know Stallman ?", "stallmanlst")
go.eliza = once("eliza", "=found ? hah ! $please $continue .", "elizalst")
go.zippy = once("zippy", "yow! are we interactive yet ?", "zippylst")

for what, list in pairs { alcohol = "drnk", toke = "toklst", foul = "foullst", school = "schoollst", sports = "sportslst", math = "mathlst", chat = "chatlst" } do
  go[what] = function() say(pick(list)) end
end

-- The first word with a meaning; now and then from the other end.
local function where_to(sent)
  while sent[1] and not meaning[sent[1]] do
    sent = from(sent, 2)
    if math.random(2) == 1 then
      local back = {}
      for i = #sent, 1, -1 do back[#back + 1] = sent[i] end
      sent = back
    end
  end
  if not sent[1] then return pick("where_out") end
  v.found = sent[1]
  return meaning[sent[1]]
end

local byes = set_of { "good bye", "see you later", "i quit", "so long", "go away", "get lost" }
local bye_words = words "bye halt break quit done exit goodbye stop pause"
local question_words = words "are is do has have how when where who why"

local function answer(sent)
  local s, first = table.concat(sent, " "), sent[1]
  v.sent = sent
  if s == "foo" then return say("bar! $please $continue .") end
  if greetings[s] then return say("i'm ok .  $describe yourself .") end
  if byes[s] or bye_words[first] then return say(pick("bye")) end
  if first == "you" and abusewords[sent[2]] then
    v.found = sent[2]
    return say(pick("abuselst"))
  end
  if first == "whatmeans" then return say { "the", "word", sent[2] or "", "means", meaning[sent[2]] or "nil", "to", "me" } end
  if question_words[first] then return say(pick("qlist")) end

  define(sent)
  if #sent > 12 then sent = shorten(sent) end
  sent = replace(replace(sent, replacements), typos)
  if index(sent, "am") and not index(sent, "me") and not index(sent, "i") then sent = replace(sent, { am = "are" }) end
  v.sent = sent
  if sent[1] == "yow" then return go.zippy() end
  if #sent < 2 then return go[meaning[sent[1]] == "howdy" and "howdy" or "short"]() end
  if index(sent, "am") then sent = replace(sent, { me = "i" }) end
  sent = fixup(sent)
  v.sent = sent
  if sent[1] == "do" and sent[2] == "not" then
    if math.random(3) == 1 then return say("are you $afraidof that ?") end
    if math.random(2) == 1 then
      say("don't tell me what to do . i am the doctor here!")
      return go.rthing()
    end
    v.rest = from(sent, 3)
    return say("$whysay that i shouldn't =rest ?")
  end
  go[where_to(sent)]()
end

-- A line of the buffer as a sentence: the last one, when two spaces part them as Emacs has it.
local function read(line)
  local t = {}
  for w in (line:match(".*[.?!]%s%s+(.*)") or line):lower():gmatch("[%w'\128-\255]+") do t[#t + 1] = w end
  return t
end

-- Runs while the doctor waits for a word, so `ask` can be anywhere in the grammar.
local thinking

prowl.command.set("doctor.open", function()
  start()
  thinking, said = nil, {}
  prowl.buffer.new("doctor")
  say("i am the psychotherapist . $please $describe your $problems . each time you are finished talking, press Enter .")
  prowl.buffer.append(said[1] .. "\n\n")
  prowl.command.run("mode.insert")
end)

prowl.command.set("doctor.answer", function()
  if not l then start() end
  local sent = read(prowl.buffer.text():match("([^\n]*)$"))
  said = {}
  if not thinking then
    count = count + 1
    thinking = coroutine.create(answer)
  end
  local ok, question = coroutine.resume(thinking, sent)
  if coroutine.status(thinking) == "dead" then thinking = nil end
  if not ok then error(question, 0) end
  if question then said[#said + 1] = question:sub(1, 1):upper() .. question:sub(2) end
  prowl.buffer.append("\n\n" .. table.concat(said, "\n") .. "\n\n")
end)

prowl.keymap.set("doctor", "enter", "doctor.answer")
