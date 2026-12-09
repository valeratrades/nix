require('vim._core.ui2').enable({}) -- no hit-enter prompts: overflowing messages collapse to `[+x]`, full text via `g<`
vim.api.nvim_create_autocmd("SwapExists", { callback = function() vim.v.swapchoice = "e" end }) -- E325 never prompts; a stale swap is left on disk for `nvim -r`

-- Create/update symlink to rust_plugins.so
-- This must happen BEFORE trying to require the plugin
local lua_so_path = vim.fn.stdpath('config') .. '/lua/rust_plugins.so'
local result_so_path = vim.fn.stdpath('config') .. '/rust_plugins/result/lib/rust_plugins.so'

-- Always update symlink if result exists (handles manual rebuilds)
if vim.fn.filereadable(result_so_path) == 1 then
	local is_symlink = vim.fn.getftype(lua_so_path) == 'link'
	local exists = vim.fn.filereadable(lua_so_path) == 1

	if not is_symlink or not exists then
		vim.fn.system(string.format('ln -sf %s %s', result_so_path, lua_so_path))
	end
end

-- Auto-rebuild Rust plugins if needed
local ok, rust_plugins = pcall(require, 'rust_plugins')
if not ok then
	-- First time setup - plugin doesn't exist, force build synchronously
	print("Rust plugins not found, building...")
	vim.fn.system('cd ' .. vim.fn.stdpath('config') .. '/rust_plugins && nix build')
	print("✓ Rust plugins built")

	-- Create symlink after build
	vim.fn.system(string.format('ln -sf %s %s', result_so_path, lua_so_path))

	-- Load the plugin
	rust_plugins = require('rust_plugins')
else
	-- Plugin exists, check if rebuild needed (async)
	vim.defer_fn(function()
		if rust_plugins.rebuild_if_needed then
			-- Run rebuild in background thread
			local config_path = vim.fn.stdpath('config')
			vim.fn.jobstart({ 'sh', '-c', 'cd ' .. config_path .. '/rust_plugins && nix build 2>&1' }, {
				on_exit = function(_, exit_code)
					if exit_code == 0 then
						vim.schedule(function()
							-- Reload the plugin after successful rebuild
							package.loaded['rust_plugins'] = nil
							require('rust_plugins')
						end)
					end
				end
			})
		end
	end, 0)
end

vim.g.center_at = 1 / 3 -- where `zz` and vim's own centering put the cursor line, as a fraction of window height from the top; 1/2 is vim's, down to 1/4
require("valera")
