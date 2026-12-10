// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstddef>
#include <iosfwd>

class Array {
public:
    explicit Array(std::size_t length);
    Array(const Array& other);
    ~Array();
    Array& operator=(const Array& other);

    friend std::istream& operator>>(std::istream& input, Array& array);
    friend std::ostream& operator<<(std::ostream& output, const Array& array);

private:
    std::size_t length_;
    int* data_;
};
