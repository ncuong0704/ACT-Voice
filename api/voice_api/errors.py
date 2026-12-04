class ApiError(Exception):
    def __init__(self, status: int, code: str, message: str, retryable: bool = False):
        super().__init__(message)
        self.status = status
        self.body = {"error": {"code": code, "message": message, "retryable": retryable}}
