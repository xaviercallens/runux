# SPDX-License-Identifier: GPL-2.0
# KDIR: prepared kernel headers with Rust metadata (see scripts/x4_module.sh).
KDIR ?= /lib/modules/$(shell uname -r)/build

default:
	$(MAKE) -C $(KDIR) M=$(CURDIR) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
