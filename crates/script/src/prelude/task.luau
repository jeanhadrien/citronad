-- Coroutines resumed once a tick. The host calls `step` after the hooks.
local arena, input = ...

local tasks = {}
local current = nil
local task = {}

local function ticks(secs)
	return math.max(1, math.round(secs * arena.hz()))
end

local function yield_tick()
	if not coroutine.isyieldable() then
		error("task.wait_* only works inside run() or task.spawn", 3)
	end
	coroutine.yield()
end

function task.spawn(fn, ...)
	if type(fn) ~= "function" then
		error("task.spawn needs a function", 2)
	end
	table.insert(tasks, { co = coroutine.create(fn), args = table.pack(...), done = false })
end

function task.wait_tick()
	yield_tick()
end

function task.wait_ticks(n)
	for _ = 1, n do
		yield_tick()
	end
end

function task.wait_secs(secs)
	task.wait_ticks(ticks(secs))
end

function task.wait_until(pred, timeout_secs)
	local left = timeout_secs and ticks(timeout_secs)
	while not pred() do
		if left then
			if left <= 0 then
				return false
			end
			left -= 1
		end
		yield_tick()
	end
	return true
end

-- The minimum keeps the press that got here from counting again.
function task.wait_confirm(min_secs)
	task.wait_secs(min_secs or 0.5)
	while not input.brake_pressed() do
		yield_tick()
	end
end

function task.wait_turn(min_secs)
	task.wait_secs(min_secs or 0.5)
	while not input.turned() do
		yield_tick()
	end
	return input.turn()
end

function task.cancel_all()
	for _, t in tasks do
		if t ~= current then
			t.done = true
		end
	end
end

local function step()
	-- A task spawned during the step starts in it.
	local i = 1
	while i <= #tasks do
		local t = tasks[i]
		if not t.done then
			current = t
			local ok, err = coroutine.resume(t.co, table.unpack(t.args, 1, t.args.n))
			current = nil
			if not ok then
				error(debug.traceback(t.co, tostring(err)), 0)
			end
			t.args = { n = 0 }
			if coroutine.status(t.co) == "dead" then
				t.done = true
			end
		end
		i += 1
	end
	local live = {}
	for _, t in tasks do
		if not t.done then
			table.insert(live, t)
		end
	end
	tasks = live
end

return { task = task, step = step }
