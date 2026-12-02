def greet(name: str) -> str:
    return f"Hello, {name}"


class Greeter:
    def run(self) -> None:
        print(greet("world"))
