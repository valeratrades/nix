return {
	"valeratrades/oil.nvim",
	lazy = false, -- lazier would turn :OilSort into a cmd trigger, leaving dirs to netrw
	dependencies = { "echasnovski/mini.icons" },
	config = function()
		require("mini.icons").setup({
			--file = {
			--	[".rs"] = { glyph = "", hl = "MiniIconsOrange" },
			--},
			directory = {
				target = { glyph = "󰛫", hl = "MiniIconsGrey" },
				examples = { glyph = "󰚝", hl = "MiniIconsAzure" },
				crates = { glyph = "󰉓", hl = "MiniIconsOrange" },
				scripts = { glyph = "󱧺", hl = "MiniIconsGreen" },
				[".claude"] = { glyph = "󰚩", hl = "MiniIconsYellow" },
				[".direnv"] = { glyph = "󰉋", hl = "MiniIconsGrey" },
				[".cargo"] = { glyph = "󰏗", hl = "MiniIconsOrange" },
			},
		})
		local oil = require("oil")

		-- Session-wide toggle for detail columns (default: show details)
		local show_details = true
		local detail_columns = { "permissions", "size", "mtime", "icon" }
		local minimal_columns = { "icon" }

		local function get_columns()
			return show_details and detail_columns or minimal_columns
		end

		local function toggle_detail_columns()
			show_details = not show_details
			oil.set_columns(get_columns())
			local status = show_details and "Showing details" or "Hiding details"
			vim.notify(status, vim.log.levels.INFO)
		end

		local default_sort = { { "type", "asc" }, { "name", "asc" } }
		local by_recency = false
		vim.api.nvim_create_user_command("OilSort", function()
			by_recency = not by_recency
			oil.set_sort(by_recency and { { "mtime", "desc" } } or default_sort)
		end, { desc = "Toggle oil sort: recency <-> type+name" })

		oil.setup({
			default_file_explorer = true,
			-- Id is automatically added at the beginning, and name at the end
			-- See :help oil-columns
			-- NOTE: permissions/size/mtime require stat() on every file - very slow in large dirs
			columns = get_columns(),
			-- Buffer-local options to use for oil buffers
			buf_options = {
				buflisted = false,
				bufhidden = "hide",
			},
			-- Window-local options to use for oil buffers
			win_options = {
				wrap = false,
				signcolumn = "no",
				cursorcolumn = false,
				foldcolumn = "0",
				spell = false,
				list = false,
				conceallevel = 3,
				concealcursor = "nvic",
			},
			-- LSP file operations (workspace/willRenameFiles). In big Rust repos a
			-- busy rust-analyzer can exceed the 1000ms default and Oil silently SKIPS
			-- the rename. Give it room and autosave the edits it does produce.
			lsp_file_methods = {
				enabled = true,
				timeout_ms = 5000,
				autosave_changes = true,
			},
			-- Skip the confirmation popup for simple operations
			skip_confirm_for_simple_edits = true,
			-- Selecting a new/moved/renamed file or directory will prompt you to save changes first
			prompt_save_on_select_new_entry = false,
			-- Oil will automatically delete hidden buffers after this delay
			-- You can set the delay to false to disable cleanup entirely
			-- Note that the cleanup process only starts when none of the oil buffers are currently displayed
			cleanup_delay_ms = 2000,
			-- Keymaps in oil buffer. Can be any value that `vim.keymap.set` accepts OR a table of keymap
			-- options with a `callback` (e.g. { callback = function() ... end, desc = "", mode = "n" })
			-- Additionally, if it is a string that matches "actions.<name>",
			-- it will use the mapping at require("oil.actions").<name>
			-- Set to `false` to remove a keymap
			-- See :help oil-actions for a list of all available actions
			keymaps = {
				["<CR>"] = "actions.select",
				["-"] = "actions.parent",
				--["<A-t>"] = "actions.select",
				--["<A-s>"] = "actions.parent",
				["g?"] = "actions.show_help",
				["<C-s>"] = "actions.select_vsplit",
				["<C-h>"] = "actions.select_split",
				["<C-t>"] = "actions.select_tab",
				["gp"] = false, -- use `<C-p>` instead
				["<C-c>"] = "actions.close",
				["<C-r>"] = "actions.refresh",
				["_"] = "actions.open_cwd",
				["`"] = "actions.cd",
				["~"] = "actions.tcd",
				["gs"] = "actions.change_sort",
				["gx"] = "actions.open_external",
				["g."] = "actions.toggle_hidden",
				["gd"] = { callback = toggle_detail_columns, desc = "Toggle detail columns" },
			},
			use_default_keymaps = true,
			view_options = {
				show_hidden = false,
				-- This function defines what is considered a "hidden" file
				is_hidden_file = function(name, bufnr)
					return name == "." or name == ".." or name == "Cargo.lock"
					--or name == "rustfmt.toml"
				end,
				-- This function defines what will never be shown, even when `show_hidden` is set
				is_always_hidden = function(name, bufnr)
					return false
				end,
				sort = default_sort,
			},
			float = {
				padding = 0,
				max_width = 0,
				max_height = 0,
				border = "rounded",
				win_options = {
					winblend = 0,
				},
				override = function(conf)
					return conf
				end,
			},
			preview_win = {
				preview_method = "load", -- needed for image.nvim to work
			},
			preview = {
				-- Width dimensions can be integers or a float between 0 and 1 (e.g. 0.4 for 40%)
				-- min_width and max_width can be a single value or a list of mixed integer/float types.
				-- max_width = {100, 0.8} means "the lesser of 100 columns or 80% of total"
				max_width = 0.9,
				-- min_width = {40, 0.4} means "the greater of 40 columns or 40% of total"
				min_width = { 40, 0.4 },
				-- optionally define an integer/float for the exact width of the preview window
				width = nil,
				-- Height dimensions can be integers or a float between 0 and 1 (e.g. 0.4 for 40%)
				-- min_height and max_height can be a single value or a list of mixed integer/float types.
				-- max_height = {80, 0.9} means "the lesser of 80 columns or 90% of total"
				max_height = 0.9,
				-- min_height = {5, 0.1} means "the greater of 5 columns or 10% of total"
				min_height = { 5, 0.1 },
				-- optionally define an integer/float for the exact height of the preview window
				height = nil,
				border = "rounded",
				win_options = {
					winblend = 0,
				},
			},
		})
		local mini_icons = require("mini.icons")
		-- `src_<ext>/` dirs: `src` glyph, colored as the `<ext>` language
		local mini_get = mini_icons.get
		mini_icons.get = function(category, name)
			local ext = category == "directory" and vim.fs.basename(name):match("^src_(.+)$")
			if not ext then return mini_get(category, name) end
			local _, hl, is_default = mini_get("extension", ext)
			return "󰴉", is_default and "MiniIconsPurple" or hl, false
		end
	end
}
