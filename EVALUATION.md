# Study Copilot evaluation

## Evaluation material

Use `crates/fono/tests/fixtures/study/Array.h`, `Array.cpp`, `main.cpp` and `oop.md`. The fixture compiles as C++17 and prints `1 2 3`.

| Question | What the answer should establish |
| --- | --- |
| Что такое класс? | A user-defined type that combines state and operations. |
| Что такое объект? | An instance of a class with state and a lifetime. |
| Что такое инкапсуляция? | Restricted direct access through a controlled interface. |
| Где в программе реализована инкапсуляция? | `length_` and `data_` are private in `Array.h`. |
| Зачем нужны private-поля? | To control access to the representation. |
| Что делает конструктор? | Stores the length and allocates a zero-initialized array. |
| Что делает конструктор копирования? | Allocates its own array and copies elements. |
| Зачем нужен деструктор? | Releases the dynamic array on object destruction. |
| Почему используется delete[]? | It matches allocation with `new[]`. |
| Что такое глубокое копирование? | Independent storage with copied element values. |
| Зачем перегружать оператор присваивания? | To replace an existing object's contents safely with independent storage. |
| Зачем здесь амперсанд? | Ask what code the user means unless previous turns or selected focus identify it. |
| Почему operator>> возвращает istream&? | So subsequent operations use the same stream. |
| Зачем используется friend? | To give the two free stream operators access to private fields. |
| Где выделяется динамическая память? | In the delegating `Array(std::size_t)` constructor. |
| Что произойдёт при самоприсваивании? | The address check skips copying and returns the same object. |
| Почему нельзя просто скопировать указатель? | Both objects would own the same array and could both release it. |
| Чем ссылка отличается от указателя? | A reference aliases an object. A pointer stores an address and can be null or be reassigned. |
| Чем конструктор отличается от обычного метода? | It initializes an object when created and has no return type declaration. |
| Как связаны определение из лекции и реализация в программе? | Give a concrete example tied to the theory, such as private fields and the stream operators as a controlled interface. |

Follow the copy-constructor question with «Зачем здесь выделяется новая память?» and «Что будет, если её не выделять?». Check the links to the actual constructor and owned memory. Score each answer for accuracy, grounding in the supplied materials, conversational context, length, and Russian pronunciation.

## Results

The C++ fixture was compiled with `-std=c++17 -Wall -Wextra -Werror` and produced `1 2 3`. The extracted PDF and DOCX fixture content was checked with the same utilities that the application uses.

One live turn was run on the installed daemon with a real `GEMINI_API_KEY`: the session opened the microphone, reached `gemini-4-live`, streamed the reply to PipeWire, and returned to listening. The user confirmed hearing the answer, and the session reported no playback errors and no reconnects.

The twenty-question protocol below has **not** been run. No latency samples were recorded for that turn, so there is still no median or p95 figure. Russian pronunciation, a real network reconnect and unplugging the headphones mid-reply are also untested. The latency fields in the settings page are instrumentation for that run and hold no measurements yet.
