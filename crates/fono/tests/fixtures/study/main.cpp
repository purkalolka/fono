// SPDX-License-Identifier: GPL-3.0-only
#include "Array.h"
#include <iostream>
#include <sstream>

int main() {
    Array original(3);
    std::istringstream input("1 2 3");
    input >> original;
    Array copy(original);
    Array assigned(0);
    assigned = copy;
    std::cout << assigned << '\n';
}
