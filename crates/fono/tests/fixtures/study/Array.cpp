// SPDX-License-Identifier: GPL-3.0-only
#include "Array.h"
#include <algorithm>
#include <iostream>
#include <utility>

Array::Array(std::size_t length) : length_(length), data_(new int[length]{}) {}

Array::Array(const Array& other) : Array(other.length_) {
    std::copy_n(other.data_, length_, data_);
}

Array::~Array() {
    delete[] data_;
}

Array& Array::operator=(const Array& other) {
    if (this != &other) {
        Array copy(other);
        std::swap(length_, copy.length_);
        std::swap(data_, copy.data_);
    }
    return *this;
}

std::istream& operator>>(std::istream& input, Array& array) {
    for (std::size_t i = 0; i < array.length_; ++i) {
        if (!(input >> array.data_[i])) break;
    }
    return input;
}

std::ostream& operator<<(std::ostream& output, const Array& array) {
    for (std::size_t i = 0; i < array.length_; ++i) {
        if (i > 0) output << ' ';
        output << array.data_[i];
    }
    return output;
}
