local function at() -- read on every use, so re-sourcing init.lua takes effect
	local v = vim.g.center_at
	assert(type(v) == "number" and v >= 1 / 4 and v <= 1 / 2, "vim.g.center_at (init.lua) must be within [1/4, 1/2]")
	return v
end

local function center()
	if at() == 1 / 2 then return vim.cmd("normal! zz") end
	local top, rows = vim.fn.line("."), 0
	local target = math.floor((vim.api.nvim_win_get_height(0) - 1) * at())
	while top > 1 do
		local prev = vim.fn.foldclosed(top - 1)
		if prev == -1 then prev = top - 1 end
		local h = vim.api.nvim_win_text_height(0, { start_row = prev - 1, end_row = top - 2 }).all
		if rows + h > target then break end
		rows, top = rows + h, prev
	end
	vim.fn.winrestview({ topline = top, topfill = 0 })
end

K({ "n", "x" }, "zz", center, { desc = "Center at vim.g.center_at", overwrite = true })

-- vim has no knob for its own centering (`normal! zz` in mappings/plugins, far jumps), so it's caught after the fact: a scroll that moved the cursor and left it where `zz` would have
local function track() vim.w.center_last = { vim.fn.line("."), vim.fn.line("w0") } end
vim.api.nvim_create_autocmd({ "CursorMoved", "CursorMovedI" }, {
	callback = function()
		local last = vim.w.center_last
		if last and last[2] == vim.fn.line("w0") then track() end -- a move that also scrolled is left for WinScrolled to see, whichever fires first
	end,
})
vim.api.nvim_create_autocmd("WinScrolled", {
	callback = function()
		if at() == 1 / 2 then return end
		local win = vim.api.nvim_get_current_win()
		local mode = vim.api.nvim_get_mode().mode:sub(1, 1)
		if not vim.v.event[tostring(win)] or mode == "c" or mode == "t" or vim.bo.buftype == "terminal" or vim.api.nvim_win_get_config(win).relative ~= "" then return end
		local last = vim.w.center_last
		if not last or last[1] ~= vim.fn.line(".") then
			local view = vim.fn.winsaveview()
			vim.cmd("normal! zz")
			local centered = vim.fn.line("w0") == view.topline and vim.fn.winsaveview().topfill == view.topfill
			vim.fn.winrestview(view)
			if centered then center() end
		end
		track()
	end,
})
