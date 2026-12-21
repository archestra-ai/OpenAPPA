# The demo mock externals: stdlib-only, one file, no dependencies.
# Each FROM and COPY --from pins its base image by digest. The tag beside the digest names the version.
FROM dhi.io/python:3.13.18-debian13-dev@sha256:18f6171c15cd8c20ee977114a210b65d699485d62f5b63961a96b8f8f44bd647
COPY --chown=65532:65532 mock_externals.py /srv/mock_externals.py
USER 65532:65532
EXPOSE 8081
ENTRYPOINT ["python", "/srv/mock_externals.py", "--host", "0.0.0.0", "--port", "8081"]
