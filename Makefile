# Shortcuts for development. build.sh does the building; the device commands need
# adb and a rooted device that allows root for the shell.

ABI ?= all
ZIP := out/CoreTaskOptimizer.zip
REMOTE := /data/local/tmp/CoreTaskOptimizer.zip
MODULE := /data/adb/modules/task_optimizer

.PHONY: help build package lint test test-module check install status log clean

help: ## Show this list
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "  make %-11s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

build: ## Build every ABI, or one with ABI=arm64-v8a
	./build.sh $(ABI)

package: ## Build every ABI and create the module zip
	./build.sh package

lint: ## Check formatting, Rust code and shell scripts
	./build.sh lint

test: ## Run the unit tests on the connected device
	./build.sh test

test-module: ## Run the module's scripts with stand-ins for Android
	./build.sh test-module

check: lint test-module test ## Run lint and all tests, before a pull request

install: package ## Install the zip on the connected device
	adb push $(ZIP) $(REMOTE)
	adb shell "su -c 'if [ -x /data/adb/ksud ]; then /data/adb/ksud module install $(REMOTE); \
		elif [ -x /data/adb/apd ]; then /data/adb/apd module install $(REMOTE); \
		else magisk --install-module $(REMOTE); fi'"
	adb shell rm -f $(REMOTE)
	@echo "Restart the device to start it: adb reboot"

status: ## Show what the installed module is doing
	adb shell "su -c '$(MODULE)/task_optimizer status'"

log: ## Follow the log of the installed module
	adb shell "su -c 'tail -n 50 -f /data/adb/task_optimizer/daemon.log'"

clean: ## Remove target/ and out/
	./build.sh clean
