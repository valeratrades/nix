function dira --wraps 'direnv allow'
	# the stale-env pitfall: a cached profile older than flake.lock/shellHook lacks new tools (e.g. treefmt),
	# and shellHook outputs only exist after an evaluation, so stage again at the end
	git add -A && direnv allow $argv && dirr && direnv exec . true && git add -A
end
function dirw
	# direnv wrap
	direnv allow && \
	$argv && \
	direnv deny
end
complete -c dirw -w direnv
# forced rebuild, for env inputs outside flake.nix/flake.lock; nix-direnv-reload rebuilds in place (keeps gcroots), nuking .direnv is the fallback
function dirr
	git add -A
	if test -x .direnv/bin/nix-direnv-reload
		find .direnv -maxdepth 1 -name '*-profile-*.rc' -delete
		.direnv/bin/nix-direnv-reload
	else
		rm -rf .direnv
		direnv allow
	end
end
complete -c dirr -w direnv
function dird --wraps 'direnv deny'; direnv deny $argv; end
